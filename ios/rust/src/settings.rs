//! What Settings reads: the device, the SSH host's profile and, for a session, its own state. Host facts come
//! over one `mu host --stdio` channel that stays open for a whole flow and carries only calls from `SAFE_CALLS`.

use std::sync::Arc;
use std::time::Duration;

use mu_front::host::startup::{STARTUP, Startup};
use russh::keys::HashAlg;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::runtime::Runtime;
use tokio::time::timeout;

use crate::lifecycle::{HostLink, Via};
use crate::{
    CONNECT_TIMEOUT, Host, MobileClient, MobileError, failed, onboarding, settings_accounts, settings_agent,
    settings_dependencies, settings_mcp, settings_memory, settings_models, settings_permissions, settings_remotes,
    settings_web,
};

/// The host calls Settings may make: start-up here, each screen group's own beside its typed wrapper. Nothing else
/// is sent, so a name that reaches the channel from the UI is checked, never trusted.
const SAFE_CALLS: &[&str] = &[STARTUP];
const GROUPS: &[&[&str]] = &[
    SAFE_CALLS,
    onboarding::CALLS,
    settings_models::CALLS,
    settings_accounts::CALLS,
    settings_permissions::CALLS,
    settings_agent::CALLS,
    settings_dependencies::CALLS,
    settings_mcp::CALLS,
    settings_remotes::CALLS,
    crate::github::CALLS,
    crate::diagnostics::CALLS,
    settings_memory::CALLS,
    settings_web::CALLS,
];
/// The longest a pushed-value wait lasts, so a screen polls rather than blocks the channel.
const PUSH_WAIT_MAX: Duration = Duration::from_secs(10);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const ARGS_MAX: usize = 64 * 1024;

pub(crate) trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// This device: the identity every connection presents and the app's protocol.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DeviceFacts {
    pub public_key: String,
    /// `SHA256:…`, the form `ssh-keygen -l` prints.
    pub fingerprint: String,
    pub app_version: String,
    pub wire: u32,
    pub min_wire: u32,
    pub sample: bool,
}

/// The host a channel is bound to and what it said about itself in its hello.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct HostFacts {
    /// `user@host:port/profile`, or `sample`: the same key the app uses to keep hosts apart.
    pub scope: String,
    pub user: String,
    pub host: String,
    pub port: u16,
    /// The profile the app asked for; empty is the host's default.
    pub profile: String,
    /// The profile the host process reports.
    pub reported_profile: String,
    pub version: String,
    pub wire: u32,
    pub home: String,
    pub profile_home: String,
    /// Where the host process started: the login directory.
    pub cwd: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct StartupFacts {
    pub warnings: Vec<String>,
    /// Tools whose model setup can be imported (`omp`, `pi`).
    pub import_sources: Vec<String>,
    pub untrusted_mcp_files: u32,
    pub refused_imports: u32,
    pub predict: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PushedValue {
    pub name: String,
    pub data_json: String,
}

/// One open host stream for a settings flow: every call goes to the same process, so what an earlier call listed
/// or started is what a later one acts on. Bound to the host and profile it was opened for.
#[derive(uniffi::Object)]
pub struct HostChannel {
    facts: HostFacts,
    link: tokio::sync::Mutex<Option<HostLink<Box<dyn Duplex>>>>,
    runtime: Arc<Runtime>,
}

pub(crate) fn scope_of(host: &Host, sample: bool) -> String {
    if sample {
        return "sample".into();
    }
    let (name, port, user) = host.connection.endpoint();
    format!("{user}@{name}:{port}/{}", host.profile)
}

fn text(info: &Value, key: &str) -> String {
    info[key].as_str().unwrap_or_default().to_owned()
}

fn startup_facts(startup: Startup) -> StartupFacts {
    StartupFacts {
        warnings: startup.warnings,
        import_sources: startup
            .import_offer
            .iter()
            .chain(startup.pi_import_offer.iter())
            .map(|o| o.source.clone())
            .collect(),
        untrusted_mcp_files: startup.untrusted_mcp.len() as u32,
        refused_imports: startup.refused_imports.len() as u32,
        predict: startup.predict,
    }
}

/// A named profile must be the one the host process reports; the default profile takes whatever the host runs.
fn check_profile(asked: &str, reported: &str) -> Result<(), MobileError> {
    if asked.is_empty() || asked == reported {
        return Ok(());
    }
    Err(failed(format!("The host answered for profile `{reported}`, not `{asked}`. Nothing was read.")))
}

fn check_scope(actual: &str, expected: &str) -> Result<(), MobileError> {
    if actual != expected {
        return Err(failed("This screen was opened for another host or profile. Go back and open it again."));
    }
    Ok(())
}

fn check_call(name: &str, args: &str) -> Result<Value, MobileError> {
    if !GROUPS.iter().any(|g| g.contains(&name)) {
        return Err(failed(format!("`{name}` is not a settings call")));
    }
    if args.len() > ARGS_MAX {
        return Err(failed("The call's arguments are too large"));
    }
    serde_json::from_str(args).map_err(|e| failed(format!("The call's arguments are not JSON: {e}")))
}

#[uniffi::export]
impl MobileClient {
    pub fn device_facts(&self) -> Result<DeviceFacts, MobileError> {
        let key = self.identity.key().public_key();
        Ok(DeviceFacts {
            public_key: self.identity.public_key().map_err(failed)?,
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            wire: mu_base::wire::WIRE,
            min_wire: mu_base::wire::MIN_WIRE,
            sample: self.identity.is_sample(),
        })
    }

    pub fn verify_settings_scope(&self, expected_scope: String) -> Result<(), MobileError> {
        let host = self.host()?;
        check_scope(&scope_of(&host, self.identity.is_sample()), &expected_scope)
    }

    /// Opens the channel Settings reads the host's profile through. `expected_scope` is the host the screen was
    /// opened for; a client that has since moved to another host or profile refuses rather than show its facts.
    pub fn open_host_channel(&self, expected_scope: String) -> Result<Arc<HostChannel>, MobileError> {
        let host = self.host()?;
        let scope = scope_of(&host, self.identity.is_sample());
        check_scope(&scope, &expected_scope)?;
        let (name, port, user) = host.connection.endpoint();
        let (name, user) = (name.to_owned(), user.to_owned());
        let opened = self
            .runtime
            .block_on(async {
                timeout(CONNECT_TIMEOUT, async {
                    let stream: Box<dyn Duplex> = Box::new(host.connection.host_stream(&host.profile, None).await?);
                    HostLink::open(stream, Via::Host).await
                })
                .await
            })
            .map_err(|_| failed("The host did not answer in time"))?
            .map_err(|e| failed(format!("{e:#}")))?;
        let reported = text(&opened.host, "profile");
        check_profile(&host.profile, &reported)?;
        let facts = HostFacts {
            scope,
            user,
            host: name,
            port,
            profile: host.profile.clone(),
            reported_profile: reported,
            version: opened.version.clone(),
            wire: opened.wire,
            home: text(&opened.host, "home"),
            profile_home: text(&opened.host, "profile_home"),
            cwd: text(&opened.host, "cwd"),
        };
        Ok(Arc::new(HostChannel { facts, link: tokio::sync::Mutex::new(Some(opened)), runtime: self.runtime.clone() }))
    }
}

impl Drop for HostChannel {
    fn drop(&mut self) {
        // The SSH stream closes its channel on the runtime, so drop it there.
        let _runtime = self.runtime.enter();
        drop(self.link.get_mut().take());
    }
}

impl HostChannel {
    /// A typed call: the arguments are serialized here and the answer decoded, so a screen group's wrapper holds no
    /// JSON handling. A secret in `args` travels in the request only; neither it nor the answer is put in an error.
    pub(crate) fn typed<A: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        args: &A,
    ) -> Result<R, MobileError> {
        self.typed_within(CALL_TIMEOUT, name, args)
    }

    pub(crate) fn typed_within<A: serde::Serialize, R: serde::de::DeserializeOwned>(
        &self,
        limit: Duration,
        name: &str,
        args: &A,
    ) -> Result<R, MobileError> {
        let args = serde_json::to_string(args).map_err(|_| failed("The call's arguments could not be encoded"))?;
        let answer = self.call_within(limit, name.to_owned(), args)?;
        serde_json::from_str(&answer).map_err(|e| failed(format!("unexpected answer to {name}: {e}")))
    }

    /// Stands in for an older host.
    #[cfg(test)]
    pub(crate) fn claim_wire(&mut self, wire: u32) {
        self.facts.wire = wire;
    }

    pub(crate) fn require_wire(&self, wire: u32, feature: &str) -> Result<(), MobileError> {
        if self.facts.wire < wire {
            return Err(failed(format!("{feature} needs host protocol {wire} or later. Update mu on the host.")));
        }
        Ok(())
    }

    /// One call on the channel's stream. `args_json` is the call's arguments as JSON (`null` for none); the answer
    /// is JSON text. A failed stream closes the channel; a refusal by the host does not.
    pub(crate) fn call(&self, name: String, args_json: String) -> Result<String, MobileError> {
        self.call_within(CALL_TIMEOUT, name, args_json)
    }

    fn call_within(&self, limit: Duration, name: String, args_json: String) -> Result<String, MobileError> {
        let args = check_call(&name, &args_json)?;
        let answer = self.runtime.block_on(async {
            let mut slot = self.link.lock().await;
            let link = slot.as_mut().ok_or_else(|| failed("The host channel is closed. Open Settings again."))?;
            let result = timeout(limit, link.call(&name, args)).await;
            if result.is_err() || link.broken {
                *slot = None;
            }
            result.map_err(|_| failed(format!("{name} timed out")))?.map_err(|e| failed(format!("{e:#}")))
        })?;
        Ok(answer.to_string())
    }

    /// Waits up to `millis` (at most ten seconds) for the host to push something unasked, then returns what has
    /// been pushed, oldest first. A flow whose steps follow its call (a sign-in) polls this.
    pub(crate) fn wait_pushed(&self, millis: u32) -> Result<Vec<PushedValue>, MobileError> {
        let wait = Duration::from_millis(u64::from(millis)).min(PUSH_WAIT_MAX);
        self.runtime.block_on(async {
            let mut slot = self.link.lock().await;
            let link = slot.as_mut().ok_or_else(|| failed("The host channel is closed. Open Settings again."))?;
            if link.pushed.is_empty() {
                let result = link.wait_push(wait).await;
                if link.broken {
                    *slot = None;
                }
                result.map_err(|e| failed(format!("{e:#}")))?;
            }
            Ok(slot
                .as_mut()
                .map(|link| {
                    std::mem::take(&mut link.pushed)
                        .into_iter()
                        .map(|p| PushedValue { name: p.name, data_json: p.data.to_string() })
                        .collect()
                })
                .unwrap_or_default())
        })
    }
}

#[uniffi::export]
impl HostChannel {
    pub fn facts(&self) -> HostFacts {
        self.facts.clone()
    }

    /// Start-up warnings and pending decisions on the host.
    pub fn startup(&self) -> Result<StartupFacts, MobileError> {
        let answer = self.call(STARTUP.into(), "null".into())?;
        serde_json::from_str(&answer).map(startup_facts).map_err(|e| failed(format!("unexpected startup answer: {e}")))
    }

    pub fn is_open(&self) -> bool {
        self.runtime.block_on(async { self.link.lock().await.is_some() })
    }

    pub fn close(&self) {
        self.runtime.block_on(async {
            if let Some(link) = self.link.lock().await.take() {
                link.close().await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_calls_with_json_arguments_pass() {
        assert_eq!(check_call("startup", "null").unwrap(), Value::Null);
        assert!(check_call("startup", "{").unwrap_err().to_string().contains("not JSON"));
        assert!(check_call("bash", "null").unwrap_err().to_string().contains("not a settings call"));
        assert!(check_call("startup", &"1".repeat(ARGS_MAX + 1)).is_err());
    }

    #[test]
    fn a_named_profile_must_match_what_the_host_reports() {
        assert!(check_profile("work", "work").is_ok());
        assert!(check_profile("", "anything").is_ok());
        assert!(check_profile("work", "").unwrap_err().to_string().contains("not `work`"));
        assert!(check_profile("work", "home").is_err());
    }

    #[test]
    fn startup_decisions_are_counted_not_listed() {
        let startup: Startup = serde_json::from_value(serde_json::json!({
            "warnings": ["key store locked"],
            "import_offer": {"source": "omp", "lines": [], "models_path": "/m"},
            "untrusted_mcp": [{"file": "/a/.mcp.json", "digest": "d", "servers": []}],
            "refused_imports": [],
            "predict": true
        }))
        .unwrap();
        let facts = startup_facts(startup);
        assert_eq!(facts.warnings, ["key store locked"]);
        assert_eq!(
            (facts.import_sources.as_slice(), facts.untrusted_mcp_files, facts.predict),
            (["omp".to_owned()].as_slice(), 1, true)
        );
    }
}
