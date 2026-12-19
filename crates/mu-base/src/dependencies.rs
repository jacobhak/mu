use serde::{Deserialize, Serialize};

/// `()` -> `Vec<Dependency>`: every dependency with its state on the host. Nothing is downloaded.
pub const DEPENDENCIES: &str = "dependencies";
/// `PlanRequest` -> `Plan`: what an action would do, to show before asking. Changes nothing.
pub const DEPENDENCY_PLAN: &str = "dependency_plan";
/// `RunRequest` -> `()`: runs a confirmed plan; its steps follow as pushed `DEPENDENCY_STEP`s.
pub const DEPENDENCY_RUN: &str = "dependency_run";
/// `()` -> `()`: stops the running action; a download is dropped and a half-written file never replaces one.
pub const DEPENDENCY_CANCEL: &str = "dependency_cancel";
/// Pushed: one `Step` of the running action.
pub const DEPENDENCY_STEP: &str = "dependency_step";

/// Where a dependency comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// mu downloads a pinned release, checks its SHA-256 and keeps it under `$MU_HOME/bin`.
    Pinned,
    /// The user's own program (Claude Code, Codex, Antigravity): mu finds it and says how to install it.
    External,
    /// Data a plugin of mu downloads and verifies itself (the prediction weights).
    Data,
    /// A program an MCP server in the config runs: mu only reports it.
    Mcp,
}

/// How a dependency is, apart from signing in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Missing,
    /// Present and usable.
    Ok,
    /// Present, usable, and not at the pin mu ships (only a pinned dependency can be behind).
    Behind,
    /// Present, but a version mu does not work with.
    Incompatible,
    /// Present, but it does not run or does not report a version.
    Broken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Install,
    Update,
    Remove,
    /// Choose this dependency's gateway plugin in `[gateway] plugin`.
    Activate,
}

impl Action {
    pub const NAMES: [&'static str; 4] = ["install", "update", "remove", "activate"];

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "install" => Some(Self::Install),
            "update" => Some(Self::Update),
            "remove" => Some(Self::Remove),
            "activate" => Some(Self::Activate),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
            Self::Remove => "remove",
            Self::Activate => "activate",
        }
    }
}

/// Signing in is its own question: a dependency can be installed and signed out. `login` is how to sign in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auth {
    /// `unchecked`: mu did not ask the program (listing never starts one that could open a browser).
    pub state: String,
    pub login: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Something the config asks for does not work.
    Error,
    /// Works, or can wait, but is worth fixing.
    Warning,
    Info,
}

/// One result of checking the config against what is installed (`mu doctor`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub id: String,
    pub severity: Severity,
    pub message: String,
    /// Commands or steps that fix it; mu runs none of them.
    pub fix: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dependency {
    pub id: String,
    pub label: String,
    /// What it is for, in a sentence.
    pub purpose: String,
    pub source: Source,
    pub state: State,
    pub version: Option<String>,
    /// The version mu ships for a `Pinned` dependency.
    pub pinned: Option<String>,
    /// The oldest version mu works with, when it has one.
    pub required: Option<String>,
    /// The program or data mu would use.
    pub path: Option<String>,
    /// The same program found on `PATH` when mu does not use that one (a `Pinned` dependency lives in
    /// `$MU_HOME/bin`; a copy elsewhere is never taken over or overwritten, and is not activation).
    pub elsewhere: Option<String>,
    /// mu uses it now: the chosen gateway, an enabled runtime, the configured prediction engine.
    pub enabled: bool,
    /// Why it is `Broken` or `Incompatible`, or what a missing one means for the config.
    pub detail: Option<String>,
    pub auth: Option<Auth>,
    /// Actions the host would plan for it now.
    pub actions: Vec<Action>,
    /// How to install it yourself, for an `External` one that is missing or too old: official methods only.
    pub guidance: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRequest {
    pub id: String,
    pub action: Action,
}

/// What a client shows before the user decides. Every field is about the host the action runs on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    /// The machine and profile that change.
    pub host: String,
    /// Where a download comes from.
    pub source: Option<String>,
    pub pin: Option<String>,
    /// The files that are written or removed.
    pub destination: Option<String>,
    /// How the download is checked before it is kept.
    pub verification: Option<String>,
    pub size: Option<String>,
    pub downloads: bool,
    /// What else changes: config, which gateway runs, whether anything running restarts, billing routes.
    pub impacts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Minted by the host; `RunRequest` names it.
    pub plan: String,
    pub id: String,
    pub action: Action,
    pub facts: Facts,
    /// False when mu does nothing itself (an external tool): `guidance` says what to run.
    pub runnable: bool,
    pub guidance: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRequest {
    pub plan: String,
}

/// One step of a running action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// A line the fetch printed.
    Output(String),
    /// The end. `Ok` carries what changed, in a line.
    Done(Result<String, String>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip_through_their_names() {
        for n in Action::NAMES {
            assert_eq!(Action::parse(n).unwrap().name(), n);
            assert_eq!(serde_json::to_value(Action::parse(n).unwrap()).unwrap(), serde_json::json!(n));
        }
        assert_eq!(Action::parse("rm"), None);
    }
}
