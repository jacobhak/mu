//! MCP configuration types the client needs: where a server is configured, what name it may have
//! and what an import scan found.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    /// `<profileHome>/mcp.json`
    User,
    /// `<cwd>/.mu/mcp.json`
    Project,
}

/// Only `*` and `true` allow every server (`None`). Other values can name specific servers or
/// allow none (`Some`); non-string array entries are ignored.
pub fn server_scope(v: &Value) -> Option<Vec<String>> {
    let names: Vec<&str> = match v {
        Value::Bool(true) => return None,
        Value::String(s) => match s.trim() {
            "*" | "true" => return None,
            "none" | "false" => Vec::new(),
            list => list.split(',').collect(),
        },
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    Some(names.into_iter().map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect())
}

/// The servers both scopes allow; `None` allows every server.
pub fn narrow_scope(a: Option<Vec<String>>, b: Option<Vec<String>>) -> Option<Vec<String>> {
    match (a, b) {
        (Some(mut a), Some(b)) => {
            a.retain(|n| b.contains(n));
            Some(a)
        }
        (a, b) => a.or(b),
    }
}

/// Names become part of tool names (`mcp__<server>_<tool>`), so keep them plain.
pub fn check_name(name: &str) -> Result<(), String> {
    let ok =
        !name.is_empty() && name.len() <= 48 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!("`{name}` is not a valid server name (letters, digits, `_` and `-`, up to 48)"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Human label of the source: `Claude Code`, `omp (profile work)`, `Codex`, ...
    pub tool: String,
    pub file: PathBuf,
    pub name: String,
    /// Converted to omp's format, with an explicit `type` (`stdio` or `http`).
    pub entry: Value,
    /// `stdio` or `http`.
    pub kind: String,
    /// What it runs or talks to, safe to display: the command, or `scheme://host` of the url.
    pub target: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names(n: &[&str]) -> Option<Vec<String>> {
        Some(n.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn a_scope_is_all_the_named_servers_or_none() {
        for all in [json!("*"), json!(true), json!("true")] {
            assert_eq!(server_scope(&all), None, "{all}");
        }
        for none in [json!("none"), json!(false), json!([]), json!(""), json!(null), json!(3), json!({"a": 1})] {
            assert_eq!(server_scope(&none), names(&[]), "{none}");
        }
        assert_eq!(server_scope(&json!("a, b")), names(&["a", "b"]));
        assert_eq!(server_scope(&json!(["a", " b "])), names(&["a", "b"]));
    }

    #[test]
    fn narrowing_never_adds_a_server() {
        assert_eq!(narrow_scope(None, None), None);
        assert_eq!(narrow_scope(names(&["a"]), None), names(&["a"]));
        assert_eq!(narrow_scope(None, names(&["a"])), names(&["a"]));
        assert_eq!(narrow_scope(names(&["a", "b"]), names(&["b", "c"])), names(&["b"]));
        assert_eq!(narrow_scope(names(&[]), None), names(&[]));
    }
}
