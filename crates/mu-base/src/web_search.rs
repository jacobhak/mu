//! The user's web search choice: which backend, and the text shown before choosing one.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchBackend {
    Parallel,
    Exa,
    Anthropic,
    Openai,
    #[serde(rename = "claude-code")]
    ClaudeCode,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearch {
    pub backend: SearchBackend,
    /// Parallel or Exa through their free public endpoint instead of a key.
    #[serde(default)]
    pub keyless: bool,
    /// When the user approved a keyless third party (RFC 3339). Required for `keyless`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<String>,
    /// Model for Anthropic/OpenAI search; `default_model` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl WebSearch {
    pub fn selected(backend: SearchBackend) -> Self {
        Self { backend, keyless: false, approved: None, model: None }
    }

    pub fn keyless(backend: SearchBackend, approved: String) -> Self {
        Self { backend, keyless: true, approved: Some(approved), model: None }
    }

    pub fn off() -> Self {
        Self::selected(SearchBackend::Off)
    }
}

/// The key-store id of the key a backend uses.
pub fn key_id(b: SearchBackend) -> Option<&'static str> {
    match b {
        SearchBackend::Parallel => Some("parallel"),
        SearchBackend::Exa => Some("exa"),
        SearchBackend::Anthropic => Some("anthropic"),
        SearchBackend::Openai => Some("openai"),
        SearchBackend::ClaudeCode | SearchBackend::Off => None,
    }
}

pub fn default_model(b: SearchBackend) -> Option<&'static str> {
    match b {
        SearchBackend::Anthropic => Some("claude-haiku-4-5"),
        SearchBackend::Openai => Some("gpt-5.5"),
        _ => None,
    }
}

pub fn parse_backend(s: &str) -> Option<SearchBackend> {
    match s {
        "parallel" => Some(SearchBackend::Parallel),
        "exa" => Some(SearchBackend::Exa),
        "anthropic" => Some(SearchBackend::Anthropic),
        "openai" => Some(SearchBackend::Openai),
        "claude-code" => Some(SearchBackend::ClaudeCode),
        "off" => Some(SearchBackend::Off),
        _ => None,
    }
}

/// What the user is told, with the privacy and billing terms, before choosing a backend.
pub fn about(b: SearchBackend, keyless: bool) -> &'static str {
    match (b, keyless) {
        (SearchBackend::Parallel, true) => {
            "Parallel Web Systems, Inc. (Palo Alto, US) runs this free endpoint (search.parallel.ai): no account, lower rate limit. Each search sends the query the model writes, not your files or conversation. Parallel's customer terms let it use queries to train its models, and it publishes no retention terms for the free endpoint."
        }
        (SearchBackend::Parallel, false) => {
            "Searches go to Parallel's API on your key, billed per request by Parallel. Parallel's customer terms let it use queries to train its models unless you have a zero-data-retention plan."
        }
        (SearchBackend::Exa, true) => {
            "Exa Labs, Inc. (San Francisco, US) runs this free endpoint (mcp.exa.ai) at an unpublished rate limit. Each search sends the query the model writes, not your files or conversation. Exa's privacy policy says query data is used to train its models; zero data retention is only on its Enterprise plan."
        }
        (SearchBackend::Exa, false) => {
            "Searches go to Exa's API on your key: $10 of free credits a month, then $7 per 1,000 searches plus $1 per 1,000 page summaries. Exa's privacy policy says query data is used to train its models."
        }
        (SearchBackend::Anthropic, _) => {
            "Searches run Anthropic's web search tool with claude-haiku-4-5 on your Anthropic API key, billed per search and per token by Anthropic. The key is not used for chat models unless you turn that on in /login."
        }
        (SearchBackend::Openai, _) => {
            "Searches run OpenAI's web search tool with gpt-5.5 on your OpenAI API key, billed per search call and per token by OpenAI. The key is not used for chat models unless you turn that on in /login."
        }
        (SearchBackend::ClaudeCode, _) => "Haiku searches using your Claude Code quota.",
        (SearchBackend::Off, _) => "mu’s web search is off. Native CLI search is unchanged.",
    }
}

pub fn label(b: SearchBackend, keyless: bool) -> &'static str {
    match (b, keyless) {
        (SearchBackend::Parallel, true) => "Parallel (no key)",
        (SearchBackend::Parallel, false) => "Parallel (API key)",
        (SearchBackend::Exa, true) => "Exa (no key)",
        (SearchBackend::Exa, false) => "Exa (API key)",
        (SearchBackend::Anthropic, _) => "Anthropic web search (API key)",
        (SearchBackend::Openai, _) => "OpenAI web search (API key)",
        (SearchBackend::ClaudeCode, _) => "Claude Code",
        (SearchBackend::Off, _) => "Off",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_backend_has_text_and_a_key_id() {
        for b in [SearchBackend::Parallel, SearchBackend::Exa, SearchBackend::Anthropic, SearchBackend::Openai] {
            assert!(key_id(b).is_some() && !about(b, false).is_empty() && !label(b, false).is_empty());
            assert_eq!(parse_backend(key_id(b).unwrap()), Some(b));
        }
        assert_eq!(key_id(SearchBackend::Off), None);
        assert_eq!(parse_backend("off"), Some(SearchBackend::Off));
        assert_eq!(default_model(SearchBackend::Openai), Some("gpt-5.5"));
    }
}
