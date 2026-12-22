//! What a client reads to see how the host is set up: where mu runs from, what in the config does not work,
//! and the effective configuration with every secret hidden. Both are read only; a change is made through the
//! settings call that owns it.
use super::github::GithubStatus;
use super::remotes::{ConfigFile, Scope};
use mu_base::dependencies::Finding;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const DIAGNOSTICS: &str = "diagnostics";
pub const CONFIG_INSPECT: &str = "config_inspect";

pub const VALUE_MAX: usize = 300;
pub const HIDDEN: &str = "hidden";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsArgs {
    /// The directory whose GitHub repository and dependency inputs apply.
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostics {
    pub mu_home: String,
    pub profile: Option<String>,
    pub os: String,
    pub arch: String,
    pub wire: u32,
    pub min_wire: u32,
    pub files: Vec<ConfigFile>,
    /// The gateway in use, or a sentence saying there is none.
    pub gateway: String,
    pub findings: Vec<Finding>,
    pub github: GithubStatus,
    /// Problems reading the config files.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigEntry {
    /// The dotted key below its section.
    pub key: String,
    /// The value as TOML, or a note when `hidden`.
    pub value: String,
    /// The value is a credential, a command or text that carries one: it never leaves the host.
    pub hidden: bool,
    /// The file the value comes from.
    pub scope: Scope,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSection {
    pub name: String,
    pub entries: Vec<ConfigEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigView {
    pub files: Vec<ConfigFile>,
    pub sections: Vec<ConfigSection>,
    pub warnings: Vec<String>,
}

const SECRET_WORDS: &[&str] =
    &["key", "token", "secret", "password", "passwd", "credential", "authorization", "cookie", "bearer", "auth"];
/// Names that say where a secret is, not what it is.
const PLAIN_SUFFIXES: &[&str] = &["_path", "_file", "_id", "_url", "_env", "_name", "_label", "_command", "state_key"];
const SECRET_TABLES: &[&str] = &["env", "headers", "environment", "secrets"];

fn is_reference(value: &str) -> bool {
    value.strip_prefix('$').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
}

fn sensitive_url(value: &str) -> bool {
    let Some((_, rest)) = value.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority.contains('@') || rest.contains(['?', '#'])
}

/// Whether a value at `path` is hidden. A `$NAME` reference to the environment is shown: it is a name, not a value.
pub fn hides(path: &[&str], value: &str) -> bool {
    let value = value.trim();
    if is_reference(value) {
        return false;
    }
    if value.starts_with('!') || sensitive_url(value) {
        return true;
    }
    if path.iter().rev().skip(1).any(|p| SECRET_TABLES.contains(&p.to_ascii_lowercase().as_str())) {
        return true;
    }
    let last = path.last().map(|p| p.to_ascii_lowercase()).unwrap_or_default();
    let secret_named =
        SECRET_WORDS.iter().any(|w| last.contains(w)) && !PLAIN_SUFFIXES.iter().any(|s| last.ends_with(s));
    secret_named || matches!(last.as_str(), "args" | "argv") || mu_base::secrets::redact_keys(value) != value
}

fn render(value: &toml::Value) -> String {
    let mut text = match value {
        toml::Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    };
    if text.chars().count() > VALUE_MAX {
        text = text.chars().take(VALUE_MAX).collect::<String>() + "…";
    }
    text
}

fn leaves<'a>(path: &mut Vec<&'a str>, value: &'a toml::Value, out: &mut Vec<(Vec<&'a str>, &'a toml::Value)>) {
    match value {
        toml::Value::Table(t) => {
            for (k, v) in t {
                path.push(k);
                leaves(path, v, out);
                path.pop();
            }
        }
        other => out.push((path.clone(), other)),
    }
}

/// Scalars and arrays of `files`' tables, later files over earlier ones, by section.
pub fn inspect(files: &[(Scope, &Path)]) -> ConfigView {
    let mut flat: BTreeMap<Vec<String>, ConfigEntry> = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut listed = Vec::new();
    for (scope, path) in files {
        listed.push(ConfigFile { scope: *scope, path: path.display().to_string(), exists: path.is_file() });
        let (table, warned) = mu_common::config::load(&[path.to_path_buf()]);
        // TOML errors quote the offending line, which can contain a credential.
        if !warned.is_empty() {
            warnings.push(format!("{}: could not read or parse configuration; ignored", path.display()));
        }
        let mut found = Vec::new();
        for (k, v) in &table {
            let mut path = vec![k.as_str()];
            leaves(&mut path, v, &mut found);
        }
        for (path, value) in found {
            let hidden = contains_hidden(&path, value);
            let key = match path.as_slice() {
                [only] => (*only).to_owned(),
                [_, rest @ ..] => rest.join("."),
                [] => continue,
            };
            let entry =
                ConfigEntry { key, value: if hidden { HIDDEN.into() } else { render(value) }, hidden, scope: *scope };
            flat.insert(path.iter().map(|p| (*p).to_owned()).collect(), entry);
        }
    }
    let mut sections: BTreeMap<String, Vec<ConfigEntry>> = BTreeMap::new();
    for (path, entry) in flat {
        let section = if path.len() == 1 { "general".to_owned() } else { path[0].clone() };
        sections.entry(section).or_default().push(entry);
    }
    ConfigView {
        files: listed,
        sections: sections.into_iter().map(|(name, entries)| ConfigSection { name, entries }).collect(),
        warnings,
    }
}

fn render_plain(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// An array of strings hides when any one of them would.
fn contains_hidden(path: &[&str], value: &toml::Value) -> bool {
    match value {
        toml::Value::Array(a) => a.iter().any(|v| contains_hidden(path, v)),
        toml::Value::Table(t) => t.iter().any(|(k, v)| {
            let mut p = path.to_vec();
            p.push(k);
            contains_hidden(&p, v)
        }),
        _ => hides(path, &render_plain(value)),
    }
}

#[cfg(test)]
mod tests;
