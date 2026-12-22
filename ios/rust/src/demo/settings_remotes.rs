//! The sample workspace's `[remote.NAME]` entries: one shared file, no ssh. A host alias containing `down`
//! fails its check as an unresolvable name does.

use mu_front::host::remotes::{
    CheckRemote, CheckReply, ConfigFile, REMOTE_CHECK, REMOTE_REMOVE, REMOTE_SET, REMOTES, RemoteEntry, Remotes,
    RemoveRemote, Scope, SetRemote,
};
use serde_json::{Value, json};

use super::host_settings::Answered;

const FILE: &str = "/home/demo/.mu/config.toml";

pub(super) struct Sample(Vec<RemoteEntry>);

fn entry(name: &str, host: &str, state_key: Option<&str>) -> RemoteEntry {
    RemoteEntry {
        name: name.into(),
        host: host.into(),
        state_key: state_key.map(Into::into),
        scope: Scope::Shared,
        shadows_shared: false,
    }
}

impl Default for Sample {
    fn default() -> Self {
        Self(vec![entry("devbox", "devbox", Some("~/.ssh/id_ed25519")), entry("gpu-down", "gpu-down.example", None)])
    }
}

fn decode<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|e| format!("bad arguments: {e}"))
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        let result = match name {
            REMOTES => Ok(json!(Remotes {
                profile: None,
                files: vec![ConfigFile { scope: Scope::Shared, path: FILE.into(), exists: true }],
                entries: self.0.clone(),
                warnings: Vec::new(),
            })),
            REMOTE_SET => decode::<SetRemote>(args).and_then(SetRemote::validated).map(|a| {
                let next = entry(&a.name, &a.host, a.state_key.as_deref());
                match self.0.iter_mut().find(|e| e.name == a.name) {
                    Some(old) => *old = next,
                    None => {
                        self.0.push(next);
                        self.0.sort_by(|a, b| a.name.cmp(&b.name));
                    }
                }
                Value::Null
            }),
            REMOTE_REMOVE => decode::<RemoveRemote>(args).and_then(RemoveRemote::validated).and_then(|a| {
                let before = self.0.len();
                self.0.retain(|e| e.name != a.name);
                if self.0.len() == before {
                    return Err(format!("`{}` is not defined in that config.toml", a.name));
                }
                Ok(Value::Null)
            }),
            REMOTE_CHECK => decode::<CheckRemote>(args).and_then(CheckRemote::validated).and_then(|a| {
                let found = self
                    .0
                    .iter()
                    .find(|e| e.name == a.name)
                    .ok_or(format!("`{}` is not a configured remote", a.name))?;
                Ok(json!(if found.host.contains("down") {
                    CheckReply { ok: false, summary: format!("ssh: Could not resolve hostname {}", found.host) }
                } else {
                    CheckReply { ok: true, summary: format!("{} ({}): list ok, 2 agents", found.name, found.host) }
                }))
            }),
            _ => return None,
        };
        Some(match result {
            Ok(v) => Answered::ok(v),
            Err(e) => Answered::err(e),
        })
    }
}
