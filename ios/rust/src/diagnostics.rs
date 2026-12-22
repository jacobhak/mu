//! How the host is set up, read only: the facts `mu doctor` prints and the effective configuration. A value the
//! host hides (a key, a token, a command, a URL with a password) never arrives; only that it is hidden.

use mu_front::host::dependencies::Severity;
use mu_front::host::diagnostics::{CONFIG_INSPECT, ConfigView, DIAGNOSTICS, Diagnostics, DiagnosticsArgs, HIDDEN};
use mu_front::host::remotes::Scope;

use crate::MobileError;
use crate::github::GithubFacts;
use crate::settings::HostChannel;

pub(crate) const CALLS: &[&str] = &[DIAGNOSTICS, CONFIG_INSPECT];

const WIRE: u32 = 48;
const FEATURE: &str = "Diagnostics";

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FindingSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiagnosticFinding {
    pub id: String,
    pub severity: FindingSeverity,
    pub message: String,
    /// Steps that fix it. mu runs none of them.
    pub fix: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiagnosticFile {
    pub shared: bool,
    pub path: String,
    pub exists: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiagnosticsFacts {
    pub mu_home: String,
    pub profile: Option<String>,
    pub os: String,
    pub arch: String,
    pub wire: u32,
    pub min_wire: u32,
    pub files: Vec<DiagnosticFile>,
    pub gateway: String,
    pub findings: Vec<DiagnosticFinding>,
    pub github: GithubFacts,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ConfigValue {
    pub key: String,
    /// The value as TOML; empty when `hidden`.
    pub value: String,
    pub hidden: bool,
    pub shared: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ConfigGroup {
    pub name: String,
    pub values: Vec<ConfigValue>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ConfigFacts {
    pub files: Vec<DiagnosticFile>,
    pub groups: Vec<ConfigGroup>,
    pub warnings: Vec<String>,
}

fn file(f: mu_front::host::remotes::ConfigFile) -> DiagnosticFile {
    DiagnosticFile { shared: f.scope == Scope::Shared, path: f.path, exists: f.exists }
}

fn facts(d: Diagnostics) -> DiagnosticsFacts {
    DiagnosticsFacts {
        mu_home: d.mu_home,
        profile: d.profile,
        os: d.os,
        arch: d.arch,
        wire: d.wire,
        min_wire: d.min_wire,
        files: d.files.into_iter().map(file).collect(),
        gateway: d.gateway,
        findings: d
            .findings
            .into_iter()
            .map(|f| DiagnosticFinding {
                id: f.id,
                severity: match f.severity {
                    Severity::Error => FindingSeverity::Error,
                    Severity::Warning => FindingSeverity::Warning,
                    Severity::Info => FindingSeverity::Info,
                },
                message: f.message,
                fix: f.fix,
            })
            .collect(),
        github: GithubFacts { signed_in: d.github.signed_in, repo: d.github.repo },
        warnings: d.warnings,
    }
}

fn config(v: ConfigView) -> ConfigFacts {
    ConfigFacts {
        files: v.files.into_iter().map(file).collect(),
        groups: v
            .sections
            .into_iter()
            .map(|s| ConfigGroup {
                name: s.name,
                values: s
                    .entries
                    .into_iter()
                    .map(|e| {
                        // The host's note stands in for a hidden value; show none of it either way.
                        let hidden = e.hidden || e.value == HIDDEN;
                        ConfigValue {
                            key: e.key,
                            value: if hidden { String::new() } else { e.value },
                            hidden,
                            shared: e.scope == Scope::Shared,
                        }
                    })
                    .collect(),
            })
            .collect(),
        warnings: v.warnings,
    }
}

#[uniffi::export]
impl HostChannel {
    pub fn diagnostics(&self, cwd: Option<String>) -> Result<DiagnosticsFacts, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        self.typed::<_, Diagnostics>(DIAGNOSTICS, &DiagnosticsArgs { cwd }).map(facts)
    }

    /// The effective configuration of the host's profile, secrets hidden. Read only: a setting changes in the
    /// Settings screen that owns it.
    pub fn config_inspect(&self) -> Result<ConfigFacts, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        self.typed::<_, ConfigView>(CONFIG_INSPECT, &()).map(config)
    }
}

#[cfg(test)]
mod tests;
