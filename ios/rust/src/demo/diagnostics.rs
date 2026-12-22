//! The sample host's diagnostics and configuration: fixed, read only, with the values a real host would hide.

use mu_front::host::dependencies::{Finding, Severity};
use mu_front::host::diagnostics::{
    CONFIG_INSPECT, ConfigEntry, ConfigSection, ConfigView, DIAGNOSTICS, Diagnostics, HIDDEN,
};
use mu_front::host::github::GithubStatus;
use mu_front::host::remotes::{ConfigFile, Scope};
use serde_json::{Value, json};

use super::host_settings::Answered;

const FILE: &str = "/home/demo/.mu/config.toml";

#[derive(Default)]
pub(super) struct Sample;

fn file() -> ConfigFile {
    ConfigFile { scope: Scope::Shared, path: FILE.into(), exists: true }
}

fn entry(key: &str, value: &str) -> ConfigEntry {
    ConfigEntry { key: key.into(), value: value.into(), hidden: false, scope: Scope::Shared }
}

fn hidden(key: &str) -> ConfigEntry {
    ConfigEntry { key: key.into(), value: HIDDEN.into(), hidden: true, scope: Scope::Shared }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, _args: &Value) -> Option<Answered> {
        Some(Answered::ok(match name {
            DIAGNOSTICS => json!(Diagnostics {
                mu_home: "/home/demo/.mu".into(),
                profile: None,
                os: "linux".into(),
                arch: "x86_64".into(),
                wire: mu_base::wire::WIRE,
                min_wire: mu_base::wire::MIN_WIRE,
                files: vec![file()],
                gateway: "none: models served by keys and sign-ins in mu only".into(),
                findings: vec![
                    Finding {
                        id: "web-search-key".into(),
                        severity: Severity::Warning,
                        message: "Web search names a provider with no key stored.".into(),
                        fix: vec!["Add the key under Settings, Accounts.".into()],
                    },
                    Finding {
                        id: "predict".into(),
                        severity: Severity::Info,
                        message: "The prediction plugin is not installed; ghost text is off.".into(),
                        fix: vec![],
                    },
                ],
                github: GithubStatus { signed_in: true, repo: Some("acme/orders".into()) },
                warnings: vec![],
            }),
            CONFIG_INSPECT => json!(ConfigView {
                files: vec![file()],
                sections: vec![
                    ConfigSection { name: "general".into(), entries: vec![entry("theme", "\"dark\"")] },
                    ConfigSection {
                        name: "provider".into(),
                        entries: vec![
                            entry("lab.base_url", "\"https://lab.example/v1\""),
                            hidden("lab.api_key"),
                            entry("lab.key_env", "\"LAB_KEY\""),
                        ],
                    },
                    ConfigSection {
                        name: "mcp".into(),
                        entries: vec![entry("git.command", "\"git-mcp\""), hidden("git.env.GITHUB_PAT")],
                    },
                    ConfigSection { name: "remote".into(), entries: vec![entry("devbox.host", "\"devbox\"")] },
                ],
                warnings: vec![],
            }),
            _ => return None,
        }))
    }
}
