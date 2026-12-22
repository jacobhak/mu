//! Sample dependency plans change only the workspace's in-memory catalog.

use mu_front::host::dependencies::{
    Action, DEPENDENCIES, DEPENDENCY_CANCEL, DEPENDENCY_PLAN, DEPENDENCY_RUN, DEPENDENCY_STEP, Dependency, Facts, Plan,
    PlanRequest, RunRequest, Source, State, Step,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::host_settings::Answered;

const HOST: &str = "Sample workspace";
const CONFIG: &str = "/home/demo/.mu/config.toml";
const OMP_PIN: &str = "2.0.0";
const PI_PIN: &str = "3.0.0";

pub(super) struct Sample {
    omp: Option<&'static str>,
    pi: Option<&'static str>,
    gateway: &'static str,
    next: u64,
    planned: Option<Plan>,
}

impl Default for Sample {
    fn default() -> Self {
        Self { omp: Some("1.9.0"), pi: None, gateway: "omp", next: 0, planned: None }
    }
}

fn args<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| format!("bad arguments: {e}"))
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, value: &Value) -> Option<Answered> {
        let answer = match name {
            DEPENDENCIES => args::<()>(value).map(|()| Answered::ok(json!(self.catalog()))),
            DEPENDENCY_PLAN => args(value).and_then(|req| self.plan(req)).map(|plan| Answered::ok(json!(plan))),
            DEPENDENCY_RUN => args(value).and_then(|req| self.run(req)),
            DEPENDENCY_CANCEL => args::<()>(value).map(|()| Answered::ok(Value::Null)),
            _ => return None,
        };
        Some(answer.unwrap_or_else(Answered::err))
    }

    fn catalog(&self) -> Vec<Dependency> {
        let gateway = |id: &str, label: &str, pin: &str, version: Option<&str>| {
            let enabled = version.is_some() && self.gateway == id;
            let (state, mut actions) = match version {
                None => (State::Missing, vec![Action::Install]),
                Some(v) if v == pin => (State::Ok, vec![Action::Remove]),
                Some(_) => (State::Behind, vec![Action::Update, Action::Remove]),
            };
            if version.is_some() && !enabled {
                actions.push(Action::Activate);
            }
            Dependency {
                id: id.into(),
                label: label.into(),
                purpose: "Hosts models through the gateway plugin.".into(),
                source: Source::Pinned,
                state,
                version: version.map(str::to_owned),
                pinned: Some(pin.into()),
                required: None,
                path: Some(format!("/home/demo/.mu/bin/{id}")),
                elsewhere: None,
                enabled,
                detail: None,
                auth: None,
                actions,
                guidance: Vec::new(),
            }
        };
        vec![
            gateway("omp", "omp (gateway)", OMP_PIN, self.omp),
            gateway("pi", "pi (gateway-pi)", PI_PIN, self.pi),
            Dependency {
                id: "claude".into(),
                label: "Claude Code".into(),
                purpose: "Runs agent sessions through the Claude Code runtime.".into(),
                source: Source::External,
                state: State::Missing,
                version: None,
                pinned: None,
                required: None,
                path: None,
                elsewhere: None,
                enabled: false,
                detail: Some("No claude executable on PATH.".into()),
                auth: None,
                actions: vec![Action::Install],
                guidance: vec!["See the vendor’s setup guide at https://code.claude.com/docs/en/setup.".into()],
            },
            Dependency {
                id: "mcp:docs".into(),
                label: "MCP server docs".into(),
                purpose: "Runs the workspace's documentation server.".into(),
                source: Source::Mcp,
                state: State::Missing,
                version: None,
                pinned: None,
                required: None,
                path: None,
                elsewhere: None,
                enabled: true,
                detail: Some("docs-mcp is not on PATH.".into()),
                auth: None,
                actions: Vec::new(),
                guidance: vec!["Install docs-mcp on the host or change the server in MCP settings.".into()],
            },
        ]
    }

    fn plan(&mut self, req: PlanRequest) -> Result<Plan, String> {
        let dep = self.catalog().into_iter().find(|d| d.id == req.id).ok_or("unknown dependency")?;
        if !dep.actions.contains(&req.action) {
            return Err(format!("{} cannot be {}d now", dep.id, req.action.name()));
        }
        let mut facts = Facts { host: HOST.into(), ..Facts::default() };
        if dep.source == Source::Pinned {
            facts.destination = dep.path;
            match req.action {
                Action::Install | Action::Update => {
                    facts.downloads = true;
                    facts.source = Some(format!("https://example.invalid/releases/{}", dep.id));
                    facts.pin = dep.pinned;
                    facts.verification = Some("SHA-256 of the pinned release download.".into());
                    facts.size = Some("About 12 MB".into());
                    if self.gateway != dep.id {
                        facts.impacts.push("The current gateway stays selected until you activate this one.".into());
                    }
                }
                Action::Activate => {
                    facts.destination = Some(CONFIG.into());
                    let plugin = if dep.id == "pi" { "gateway-pi" } else { "gateway" };
                    facts.impacts.push(format!("Writes `[gateway] plugin = \"{plugin}\"` in the host profile."));
                }
                Action::Remove => {
                    facts.impacts.push("Removes only the copy managed by mu.".into());
                    if dep.enabled {
                        facts.impacts.push(
                            "Gateway models are unavailable until you reinstall or choose another gateway.".into(),
                        );
                    }
                }
            }
            facts.impacts.push("Sample only: no files are downloaded, written or removed.".into());
        }
        self.next += 1;
        let plan = Plan {
            plan: format!("sample-dependency-{}", self.next),
            id: req.id,
            action: req.action,
            facts,
            runnable: dep.source == Source::Pinned,
            guidance: dep.guidance,
        };
        self.planned = Some(plan.clone());
        Ok(plan)
    }

    fn run(&mut self, req: RunRequest) -> Result<Answered, String> {
        let plan = self.planned.as_ref().filter(|p| p.plan == req.plan).ok_or("unknown plan: ask for a plan first")?;
        if !plan.runnable {
            return Err("follow the guidance in the plan: mu runs no installer for this dependency".into());
        }
        let plan = self.planned.take().expect("matched the stored plan");
        let (version, gateway, pin) =
            if plan.id == "pi" { (&mut self.pi, "pi", PI_PIN) } else { (&mut self.omp, "omp", OMP_PIN) };
        let summary = match plan.action {
            Action::Install | Action::Update => {
                *version = Some(pin);
                format!("{gateway} {pin} is installed in the sample workspace.")
            }
            Action::Activate => {
                self.gateway = gateway;
                format!("{gateway} is now the sample gateway.")
            }
            Action::Remove => {
                *version = None;
                format!("Removed {gateway} from the sample workspace.")
            }
        };
        Ok(Answered::ok(Value::Null)
            .pushing(DEPENDENCY_STEP, json!(Step::Output("Applying changes to the sample catalog.".into())))
            .pushing(DEPENDENCY_STEP, json!(Step::Done(Ok(summary)))))
    }
}
