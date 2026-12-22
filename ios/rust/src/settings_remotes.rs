use mu_front::host::remotes::{
    CheckRemote, CheckReply, REMOTE_CHECK, REMOTE_REMOVE, REMOTE_SET, REMOTES, Remotes, RemoveRemote, Scope, SetRemote,
};

use crate::settings::HostChannel;
use crate::{MobileError, failed};

pub(crate) const CALLS: &[&str] = &[REMOTES, REMOTE_SET, REMOTE_REMOVE, REMOTE_CHECK];

const WIRE: u32 = 47;
const FEATURE: &str = "Remotes";

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RemoteScope {
    Shared,
    Profile,
}

impl From<Scope> for RemoteScope {
    fn from(s: Scope) -> Self {
        match s {
            Scope::Shared => Self::Shared,
            Scope::Profile => Self::Profile,
        }
    }
}

impl From<RemoteScope> for Scope {
    fn from(s: RemoteScope) -> Self {
        match s {
            RemoteScope::Shared => Self::Shared,
            RemoteScope::Profile => Self::Profile,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RemoteConfigFile {
    pub scope: RemoteScope,
    pub path: String,
    pub exists: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RemoteDefinition {
    pub name: String,
    pub host: String,
    pub state_key: Option<String>,
    pub scope: RemoteScope,
    pub shadows_shared: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RemotesFacts {
    pub profile: Option<String>,
    pub files: Vec<RemoteConfigFile>,
    pub entries: Vec<RemoteDefinition>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RemoteCheckResult {
    pub ok: bool,
    pub summary: String,
}

impl From<Remotes> for RemotesFacts {
    fn from(r: Remotes) -> Self {
        Self {
            profile: r.profile,
            files: r
                .files
                .into_iter()
                .map(|f| RemoteConfigFile { scope: f.scope.into(), path: f.path, exists: f.exists })
                .collect(),
            entries: r
                .entries
                .into_iter()
                .map(|e| RemoteDefinition {
                    name: e.name,
                    host: e.host,
                    state_key: e.state_key,
                    scope: e.scope.into(),
                    shadows_shared: e.shadows_shared,
                })
                .collect(),
            warnings: r.warnings,
        }
    }
}

fn refused(e: String) -> MobileError {
    failed(e)
}

#[uniffi::export]
impl HostChannel {
    pub fn remotes(&self) -> Result<RemotesFacts, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        self.typed::<_, Remotes>(REMOTES, &()).map(Into::into)
    }

    /// Adds or edits `name` in the file of `scope` (`None`: the host picks the file that holds it, else the
    /// profile's). Shape is checked here too, so a bad value never leaves the device.
    pub fn set_remote(
        &self,
        name: String,
        host: String,
        state_key: Option<String>,
        scope: Option<RemoteScope>,
    ) -> Result<(), MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let call = SetRemote { name, host, state_key, scope: scope.map(Into::into), allow_shadow: false }
            .validated()
            .map_err(refused)?;
        self.typed::<_, ()>(REMOTE_SET, &call)
    }

    pub fn remove_remote(&self, name: String, scope: Option<RemoteScope>) -> Result<(), MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let call = RemoveRemote { name, scope: scope.map(Into::into) }.validated().map_err(refused)?;
        self.typed::<_, ()>(REMOTE_REMOVE, &call)
    }

    /// Runs the host's own `mu remote check`: ssh from the host to its remote, never from this device.
    pub fn check_remote(&self, name: String) -> Result<RemoteCheckResult, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let call = CheckRemote { name }.validated().map_err(refused)?;
        let reply: CheckReply = self.typed(REMOTE_CHECK, &call)?;
        Ok(RemoteCheckResult { ok: reply.ok, summary: reply.summary })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;

    #[test]
    fn remotes_are_added_edited_checked_and_removed_without_touching_the_others() {
        let host = MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap();
        let before = host.remotes().unwrap();
        assert_eq!(before.files.len(), 1);
        let names: Vec<_> = before.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["devbox", "gpu-down"]);

        host.set_remote("buildbox".into(), "build-1".into(), Some("~/.ssh/build".into()), None).unwrap();
        host.set_remote("buildbox".into(), "build-2".into(), None, None).unwrap();
        let after = host.remotes().unwrap();
        let build = after.entries.iter().find(|e| e.name == "buildbox").unwrap();
        assert_eq!((build.host.as_str(), build.state_key.as_deref()), ("build-2", None));
        assert_eq!(
            after.entries.iter().find(|e| e.name == "devbox"),
            before.entries.iter().find(|e| e.name == "devbox")
        );

        assert!(host.check_remote("buildbox".into()).unwrap().ok);
        let down = host.check_remote("gpu-down".into()).unwrap();
        assert!(!down.ok && down.summary.contains("Could not resolve"), "{down:?}");
        assert!(host.check_remote("missing".into()).is_err());

        host.remove_remote("buildbox".into(), None).unwrap();
        let names: Vec<_> = host.remotes().unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["devbox", "gpu-down"]);
        assert!(host.remove_remote("buildbox".into(), None).is_err());
    }

    #[test]
    fn bad_names_hosts_and_key_paths_are_refused_before_and_by_the_host() {
        let host = MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap();
        let set = |n: &str, h: &str, k: Option<&str>| host.set_remote(n.into(), h.into(), k.map(Into::into), None);
        assert!(set("local", "h", None).unwrap_err().to_string().contains("reserved"));
        assert!(set("-x", "h", None).is_err());
        assert!(set("a b", "h", None).is_err());
        assert!(set("n", "-oProxyCommand=x", None).is_err());
        assert!(set("n", "a;b", None).is_err());
        assert!(set("n", "h", Some("relative/key")).is_err());
        assert!(host.remove_remote("-x".into(), None).is_err());
        assert!(host.check_remote("local".into()).is_err());
        // The sample host applies the same rules to a call that skipped the wrapper.
        let raw = serde_json::json!({"name": "bad name", "host": "h"}).to_string();
        assert!(host.call(REMOTE_SET.into(), raw).is_err());
        let names: Vec<_> = host.remotes().unwrap().entries.into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["devbox", "gpu-down"]);
    }
}
