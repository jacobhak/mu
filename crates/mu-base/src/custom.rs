//! Custom endpoint types the client needs: the data, the validators the panel runs and the words
//! shown for them, without the provider that talks to the endpoint.

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Defaults of a custom model whose limits nobody configured or discovered.
pub const DEFAULT_CONTEXT: u32 = 32_768;
pub const DEFAULT_OUTPUT: u32 = 4_096;

/// Request fields mu owns; an extra-body map may not replace them at its root.
pub const RESERVED_BODY_KEYS: [&str; 11] = [
    "model",
    "messages",
    "tools",
    "tool_choice",
    "functions",
    "function_call",
    "stream",
    "stream_options",
    "max_tokens",
    "max_completion_tokens",
    "reasoning_effort",
];

/// The effort names a model's ladder may use, lowest first.
pub const EFFORT_LADDER: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// The fields a Chat Completions server may carry its reasoning text in.
pub const REASONING_FIELDS: [&str; 3] = ["reasoning_content", "reasoning", "reasoning_text"];

/// Provider ids mu uses itself (chat providers, search services, `chatgpt` and `custom`); a
/// custom endpoint may not take one.
pub const BUILTIN_IDS: [&str; 8] =
    ["anthropic", "openai", "baseten", "openai-chatgpt", "parallel", "exa", "chatgpt", "custom"];

/// The ladder a model gets when nobody chose one: the levels an effort-capable server is
/// expected to take.
pub fn default_efforts() -> Vec<String> {
    ["low", "medium", "high"].map(String::from).to_vec()
}

/// `reasoning_effort`-style names for a model's ladder: known, unique and lowest first.
pub fn check_efforts(efforts: &[String]) -> Result<()> {
    let mut last = None;
    for e in efforts {
        let rank = EFFORT_LADDER
            .iter()
            .position(|n| n == e)
            .ok_or_else(|| anyhow!("unknown effort `{e}` (one of {})", EFFORT_LADDER.join(", ")))?;
        if last.is_some_and(|l| rank <= l) {
            bail!("efforts must be unique and ascending ({})", EFFORT_LADDER.join(", "));
        }
        last = Some(rank);
    }
    Ok(())
}

/// The state of a custom endpoint's credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyState {
    NotNeeded,
    Saved,
    /// Stored but not enabled for chat.
    Disabled,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthMode {
    /// A key from the auth store, sent as `Authorization: Bearer`.
    #[default]
    Bearer,
    /// No credential; no auth header is sent.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reasoning {
    #[default]
    None,
    /// `reasoning_effort` from the model's `efforts` ladder.
    Effort,
    /// Request-parameter switches (`extra_body_on` / `extra_body_off`).
    Template,
}

impl Reasoning {
    pub const NAMES: [&'static str; 3] = ["none", "effort", "template"];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Effort => "effort",
            Self::Template => "template",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "none" => Self::None,
            "effort" => Self::Effort,
            "template" => Self::Template,
            _ => return None,
        })
    }
}

/// What a model's tokens cost: dollars per million tokens, as the catalog and the providers' own
/// listings give them. Every field is 0 unless configured.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rates {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub input: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub output: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_read: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write: f64,
}

fn is_zero(n: &f64) -> bool {
    *n == 0.0
}

impl Rates {
    pub fn validate(&self) -> Result<()> {
        for (name, rate) in [
            ("input", self.input),
            ("output", self.output),
            ("cache_read", self.cache_read),
            ("cache_write", self.cache_write),
        ] {
            if !rate.is_finite() || rate < 0.0 {
                bail!("cost.{name} must be a dollar rate per million tokens, zero or more");
            }
        }
        Ok(())
    }
}

/// The input and output rates as the model lists show them: `$0.3/M in, $1.2/M out`.
pub fn cost_summary(cost: &Rates) -> String {
    format!("${}/M in, ${}/M out", cost.input, cost.output)
}

/// A model a custom endpoint lists. Missing metadata is unknown, never a limit or a price.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomRow {
    pub id: String,
    pub context_length: Option<u32>,
    pub max_completion_tokens: Option<u32>,
}

/// A name `$NAME` may refer to: letters, digits and `_`, not starting with a digit.
pub fn valid_env_name(n: &str) -> bool {
    !n.is_empty()
        && !n.starts_with(|c: char| c.is_ascii_digit())
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The environment variable a provider's key conventionally comes from; also its redaction label.
pub fn env_hint(id: &str) -> String {
    format!("{}_API_KEY", id.to_ascii_uppercase().replace('-', "_"))
}

/// A `!command` as shown to a user: its program name only, since the arguments can hold a key.
pub fn cmd_label(cmd: &str) -> String {
    let prog = cmd.split_whitespace().next().unwrap_or_default();
    crate::secrets::redact_keys(&format!("!{prog} …"))
}

/// An id for `[providers.<id>]` and for selectors: `[a-z][a-z0-9_-]*`, and not one mu already uses.
pub fn check_id(id: &str) -> Result<()> {
    let mut chars = id.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !ok {
        bail!("provider id `{id}` must start with a lowercase letter and use only a-z, 0-9, `-` and `_`");
    }
    if BUILTIN_IDS.contains(&id) {
        bail!("`{id}` is a name mu already uses; pick another provider id");
    }
    Ok(())
}

/// Accepts `https://…`, or `http://` only to a loopback host. The bearer token must never go
/// over plain HTTP to anywhere else.
pub fn validate_url(url: &str) -> Result<String> {
    let url = url.trim().trim_end_matches('/');
    let (scheme, rest) = url.split_once("://").ok_or_else(|| anyhow!("URL `{url}` has no scheme"))?;
    let auth = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let auth = auth.rsplit_once('@').map_or(auth, |(_, h)| h);
    let host = match auth.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or(v6, |(h, _)| h),
        None => auth.split(':').next().unwrap_or_default(),
    };
    if host.is_empty() {
        return Err(anyhow!("URL `{url}` has no host"));
    }
    let loopback =
        host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback());
    match scheme.to_ascii_lowercase().as_str() {
        "https" => Ok(url.to_string()),
        "http" if loopback => Ok(url.to_string()),
        "http" => Err(anyhow!("refusing URL `{url}`: http is only allowed to loopback; use https")),
        other => Err(anyhow!("refusing URL `{url}`: unsupported scheme `{other}`")),
    }
}

/// A base URL a stored entry or `--base-url` may use: `validate_url`, and no credentials
/// (a password in the URL would sit in the file and show in `mu auth list`).
pub fn check_stored_url(url: &str) -> Result<String> {
    let url = url.trim();
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    if rest.split(['/', '?', '#']).next().unwrap_or_default().contains('@') {
        bail!("a base URL must not contain a user name or password");
    }
    validate_url(url)
}

/// The base URL of an endpoint: https (or http to loopback), no credentials, query or fragment,
/// no trailing slash. `/v1` is never guessed or appended.
pub fn check_base_url(url: &str) -> Result<String> {
    let url = check_stored_url(url)?;
    if url.contains(['?', '#']) {
        bail!("the base URL must not carry a query string or fragment");
    }
    Ok(url)
}

/// A request-extra map: the root may not replace anything mu owns.
pub fn check_extra(name: &str, map: &Map<String, Value>) -> Result<()> {
    if let Some(k) = map.keys().find(|k| RESERVED_BODY_KEYS.contains(&k.as_str())) {
        bail!("{name}.{k} would replace a field mu sets itself; use the typed settings instead");
    }
    Ok(())
}

/// One request switch (`extra_body_on` / `extra_body_off`) as text: a dotted path and a JSON
/// value, e.g. `chat_template_kwargs.enable_thinking = true`. A value that is not JSON is a string.
pub fn set_switch(map: &mut Map<String, Value>, entry: &str) -> Result<(), String> {
    let (path, raw) = entry.split_once('=').ok_or_else(|| {
        format!(
            "`{}` is not a switch; write `path = value`, e.g. chat_template_kwargs.enable_thinking = true",
            entry.trim()
        )
    })?;
    let (path, raw) = (path.trim(), raw.trim());
    if path.is_empty() || raw.is_empty() {
        return Err("a switch is `path = value`, with both sides filled in".into());
    }
    let value = serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()));
    let segs: Vec<&str> = path.split('.').map(str::trim).collect();
    if segs.iter().any(|s| s.is_empty()) {
        return Err(format!("`{path}` has an empty key"));
    }
    insert_switch(map, &segs, path, value)
}

fn insert_switch(map: &mut Map<String, Value>, segs: &[&str], path: &str, value: Value) -> Result<(), String> {
    let Some((head, rest)) = segs.split_first() else { return Ok(()) };
    if rest.is_empty() {
        if map.get(*head).is_some_and(Value::is_object) {
            return Err(format!("`{path}` collides with another switch that is a table"));
        }
        map.insert((*head).to_string(), value);
        return Ok(());
    }
    let slot = map.entry((*head).to_string()).or_insert_with(|| Value::Object(Map::new()));
    match slot.as_object_mut() {
        Some(t) => insert_switch(t, rest, path, value),
        None => Err(format!("`{path}` needs `{head}` to be a table")),
    }
}

/// The switches in `text` (comma- or newline-separated), as the nested maps a request takes.
pub fn parse_switches(text: &str) -> Result<Map<String, Value>, String> {
    let mut map = Map::new();
    for entry in split_switches(text) {
        set_switch(&mut map, &entry)?;
    }
    Ok(map)
}

/// The nested maps back as `path = value` switches, one line for a whole map.
pub fn switches_text(map: &Map<String, Value>) -> String {
    fn flatten(map: &Map<String, Value>, prefix: &str, out: &mut Vec<String>) {
        for (k, v) in map {
            let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            match v {
                Value::Object(m) if !m.is_empty() => flatten(m, &path, out),
                other => out.push(format!("{path} = {other}")),
            }
        }
    }
    let mut out = Vec::new();
    flatten(map, "", &mut out);
    out.join(", ")
}

/// Splits at commas and newlines that are outside a JSON string or bracket.
fn split_switches(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quote, mut depth, mut escaped) = (false, 0i32, false);
    for c in text.chars() {
        if escaped {
            escaped = false;
            cur.push(c);
            continue;
        }
        match c {
            '\\' if quote => {
                escaped = true;
                cur.push(c);
            }
            '"' => {
                quote = !quote;
                cur.push(c);
            }
            '[' | '{' if !quote => {
                depth += 1;
                cur.push(c);
            }
            ']' | '}' if !quote => {
                depth -= 1;
                cur.push(c);
            }
            ',' | '\n' if !quote && depth <= 0 => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_loopback_http() {
        assert!(validate_url("https://gw.example.com/").is_ok());
        assert!(validate_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_url("http://localhost:1").is_ok());
        assert!(validate_url("http://[::1]:1").is_ok());
        assert!(validate_url("http://gw.example.com").is_err());
        assert!(validate_url("http://127.0.0.1.evil.com").is_err());
        assert!(validate_url("ftp://localhost").is_err());
        assert!(validate_url("gw.example.com").is_err());
    }

    #[test]
    fn request_switches_round_trip_as_text() {
        let text = "chat_template_kwargs.enable_thinking = true, \
                    chat_template_kwargs.thinking_budget = 512, note = \"a, b = c\"";
        let m = parse_switches(text).unwrap();
        assert_eq!(m["chat_template_kwargs"]["enable_thinking"], true);
        assert_eq!(m["chat_template_kwargs"]["thinking_budget"], 512);
        assert_eq!(m["note"], "a, b = c", "quoted text is one value, commas and all");
        assert_eq!(
            switches_text(&m),
            "chat_template_kwargs.enable_thinking = true, \
             chat_template_kwargs.thinking_budget = 512, note = \"a, b = c\""
        );
        // A bare word is a string; JSON values keep their type.
        assert_eq!(parse_switches("a = on").unwrap()["a"], "on");
        assert!(parse_switches("a = {b: 1}").unwrap()["a"].is_string(), "not JSON, so a string");
        assert!(parse_switches("").unwrap().is_empty());
        // Entries say what they should look like.
        assert!(parse_switches("a").unwrap_err().contains("path = value"));
        assert!(parse_switches("a = ").unwrap_err().contains("both sides"));
        assert!(parse_switches("a..b = 1").unwrap_err().contains("empty key"));
        assert!(parse_switches("a.b = 1, a = 2").unwrap_err().contains("table"));
        assert!(parse_switches("a = 2, a.b = 1").unwrap_err().contains("table"));
        let mut m = Map::new();
        set_switch(&mut m, "nested.on = false").unwrap();
        assert_eq!(switches_text(&m), "nested.on = false");
    }

    #[test]
    fn rates_read_per_million() {
        let c = Rates { input: 0.3, output: 1.2, ..Rates::default() };
        assert_eq!(cost_summary(&c), "$0.3/M in, $1.2/M out");
    }
}
