//! The `[remote.NAME]` definitions `mu remote` reaches, administered from a client. A definition is data on the
//! host: it names an ssh alias the host resolves, and a client never connects through it.
use serde::{Deserialize, Serialize};

pub const REMOTES: &str = "remotes";
pub const REMOTE_SET: &str = "remote_set";
pub const REMOTE_REMOVE: &str = "remote_remove";
pub const REMOTE_CHECK: &str = "remote_check";

pub const NAME_MAX: usize = 64;
pub const HOST_MAX: usize = 255;
pub const KEY_PATH_MAX: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// `~/.mu/config.toml`, read by every profile.
    Shared,
    /// The profile's own `config.toml`, read over the shared one.
    Profile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigFile {
    pub scope: Scope,
    pub path: String,
    pub exists: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub name: String,
    pub host: String,
    /// The key file's path as configured; its contents never leave the host.
    pub state_key: Option<String>,
    /// The file that wins for this name.
    pub scope: Scope,
    /// The profile's entry overrides one of the same name in the shared file.
    pub shadows_shared: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remotes {
    /// The profile the host process runs, if any: without one only the shared file exists.
    pub profile: Option<String>,
    pub files: Vec<ConfigFile>,
    pub entries: Vec<RemoteEntry>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetRemote {
    pub name: String,
    pub host: String,
    #[serde(default)]
    pub state_key: Option<String>,
    /// The file to write. Unset: the file that defines `name`, else the profile's, else the shared one.
    #[serde(default)]
    pub scope: Option<Scope>,
    /// Write a profile entry for a name the shared file defines, which then overrides it.
    #[serde(default)]
    pub allow_shadow: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveRemote {
    pub name: String,
    /// The file to remove it from. Unset: the file that wins for `name`.
    #[serde(default)]
    pub scope: Option<Scope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRemote {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReply {
    pub ok: bool,
    /// One line from `mu remote check`, never key material.
    pub summary: String,
}

pub fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > NAME_MAX {
        return Err(format!("A remote's name takes 1 to {NAME_MAX} characters"));
    }
    if name == "local" {
        return Err("`local` is reserved for this host".into());
    }
    if name.starts_with('-') || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
        return Err(
            "A remote's name takes letters, digits, dots, underscores and hyphens, and cannot start with a hyphen"
                .into(),
        );
    }
    Ok(())
}

/// `host` is an ssh alias that ends up on an ssh command line.
pub fn valid_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > HOST_MAX {
        return Err(format!("The ssh host alias takes 1 to {HOST_MAX} characters"));
    }
    if host.starts_with('-') || !host.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-@:+".contains(&c)) {
        return Err("The ssh host alias takes letters, digits and . _ - @ : +, and cannot start with a hyphen".into());
    }
    Ok(())
}

/// Path shape only: absolute or under `~/`, no control characters. Whether the file exists is for the host to say.
pub fn valid_state_key(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > KEY_PATH_MAX || path.chars().any(char::is_control) {
        return Err("The state key path is empty, too long or has control characters".into());
    }
    if !(path.starts_with('/') || path.starts_with("~/")) {
        return Err("The state key path starts with / or ~/".into());
    }
    if path.split('/').any(|part| part == "..") {
        return Err("The state key path cannot contain `..`".into());
    }
    Ok(())
}

impl SetRemote {
    /// Trims, drops an empty key path and checks each field.
    pub fn validated(mut self) -> Result<Self, String> {
        self.name = self.name.trim().to_owned();
        self.host = self.host.trim().to_owned();
        self.state_key = self.state_key.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty());
        valid_name(&self.name)?;
        valid_host(&self.host)?;
        if let Some(key) = &self.state_key {
            valid_state_key(key)?;
        }
        Ok(self)
    }
}

impl RemoveRemote {
    pub fn validated(mut self) -> Result<Self, String> {
        self.name = self.name.trim().to_owned();
        valid_name(&self.name)?;
        Ok(self)
    }
}

impl CheckRemote {
    pub fn validated(mut self) -> Result<Self, String> {
        self.name = self.name.trim().to_owned();
        valid_name(&self.name)?;
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str, host: &str, key: Option<&str>) -> Result<SetRemote, String> {
        SetRemote {
            name: name.into(),
            host: host.into(),
            state_key: key.map(Into::into),
            scope: None,
            allow_shadow: false,
        }
        .validated()
    }

    #[test]
    fn names_hosts_and_key_paths_are_checked_for_shape() {
        let ok = set(" dev.box_1 ", "me@devbox:22", Some(" ~/.ssh/id_ed25519 ")).unwrap();
        assert_eq!((ok.name.as_str(), ok.state_key.as_deref()), ("dev.box_1", Some("~/.ssh/id_ed25519")));
        assert_eq!(set("a", "h", Some("  ")).unwrap().state_key, None);
        for name in ["", "local", "-x", "a b", "a/b", "a;b", &"n".repeat(65)] {
            assert!(set(name, "h", None).is_err(), "{name:?}");
        }
        for host in ["", "-oProxyCommand=x", "a b", "a;b", "a$(x)", "a`b`", "a\nb", "a|b", "a&b", "a'b", "é"] {
            assert!(set("n", host, None).is_err(), "{host:?}");
        }
        for key in ["key", "../k", "/a/../b", "~/a\nb", "~user/k"] {
            assert!(set("n", "h", Some(key)).is_err(), "{key:?}");
        }
        assert!(RemoveRemote { name: "-x".into(), scope: None }.validated().is_err());
        assert!(CheckRemote { name: "local".into() }.validated().is_err());
    }
}
