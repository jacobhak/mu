use super::host::Remote;
use anyhow::{Result, bail};
use mu_base::config::MuRemote;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The configured remotes, by name. mu-base warns on stderr about the ones it drops.
pub fn load() -> BTreeMap<String, Remote> {
    from_config(mu_base::config::load_remotes())
}

fn from_config(raw: BTreeMap<String, MuRemote>) -> BTreeMap<String, Remote> {
    raw.into_iter().map(|(name, r)| (name.clone(), Remote::new(name, r))).collect()
}

/// The files `load` reads, for a watcher.
pub fn files() -> Vec<PathBuf> {
    mu_common::paths::Home::from_env().config_files()
}

fn known(remotes: &BTreeMap<String, Remote>) -> String {
    if remotes.is_empty() {
        format!(
            "none is configured; add a [remote.NAME] section with a `host` to {}",
            mu_common::paths::Home::from_env().config_path().display()
        )
    } else {
        format!("configured: {}", remotes.keys().cloned().collect::<Vec<_>>().join(", "))
    }
}

/// The remote `name` names.
pub fn pick<'a>(remotes: &'a BTreeMap<String, Remote>, name: &str) -> Result<&'a Remote> {
    match remotes.get(name) {
        Some(r) => Ok(r),
        None => bail!("unknown remote `{name}` ({})", known(remotes)),
    }
}

/// The remotes `name` selects: that one, or all.
pub fn chosen<'a>(remotes: &'a BTreeMap<String, Remote>, name: Option<&str>) -> Result<Vec<&'a Remote>> {
    Ok(match name {
        Some(n) => vec![pick(remotes, n)?],
        None => remotes.values().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(entries: &[(&str, &str, Option<&str>)]) -> BTreeMap<String, MuRemote> {
        entries
            .iter()
            .map(|(n, h, k)| (n.to_string(), MuRemote { host: h.to_string(), state_key: k.map(str::to_string) }))
            .collect()
    }

    #[test]
    fn picking_a_remote_says_what_is_configured() {
        let c = from_config(raw(&[("a", "a", None), ("b", "b", None)]));
        assert_eq!(pick(&c, "b").unwrap().host, "b");
        assert_eq!(pick(&c, "zz").unwrap_err().to_string(), "unknown remote `zz` (configured: a, b)");
        assert!(pick(&BTreeMap::new(), "x").unwrap_err().to_string().contains("none is configured"));
        assert_eq!(chosen(&c, None).unwrap().len(), 2);
        assert_eq!(chosen(&c, Some("a")).unwrap()[0].name, "a");
    }
}
