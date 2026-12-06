//! Where a credential comes from, as a front end names it to the host: in the arguments of the key
//! checks and saves and of the custom-endpoint probe and save, and nowhere in a reply.

use mu_base::custom::valid_env_name;
use mu_common::secret::Secret;
use serde::{Deserialize, Serialize};

/// Write-only: a typed key travels in a request and the host turns it into what it stores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum KeyChoice {
    /// The key the host already holds for the endpoint.
    Stored,
    Literal(Secret),
    /// The name of an environment variable the host reads (without the `$`).
    Env(String),
    /// A command the host runs for the key (without the `!`).
    Command(String),
}

impl KeyChoice {
    /// A key as typed.
    pub fn literal(text: &str) -> Self {
        Self::Literal(Secret::new(text.trim().to_string()))
    }

    /// `$NAME` or `NAME`; anything that is not a variable name is refused.
    pub fn env(name: &str) -> Result<Self, String> {
        let name = name.trim_start_matches('$').trim_end();
        if valid_env_name(name) { Ok(Self::Env(name.into())) } else { Err(REFERENCE.into()) }
    }

    /// `!command` or `command`; an empty command is refused.
    pub fn command(text: &str) -> Result<Self, String> {
        let cmd = text.trim();
        let cmd = cmd.strip_prefix('!').unwrap_or(cmd).trim();
        if cmd.is_empty() { Err(REFERENCE.into()) } else { Ok(Self::Command(cmd.into())) }
    }
}

const REFERENCE: &str = "a reference is `$ENV_NAME` or `!command`";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_built_from_what_was_typed() {
        assert_eq!(KeyChoice::env("$MODAL_KEY"), Ok(KeyChoice::Env("MODAL_KEY".into())));
        assert!(KeyChoice::env("1BAD").is_err());
        assert_eq!(KeyChoice::command("!pass show x"), Ok(KeyChoice::Command("pass show x".into())));
        assert_eq!(KeyChoice::command("pass show x"), Ok(KeyChoice::Command("pass show x".into())));
        assert!(KeyChoice::command("!").is_err());
    }

    #[test]
    fn a_choice_crosses_the_wire_and_prints_no_key() {
        let c = KeyChoice::literal(" sk-live-0123456789 ");
        let back: KeyChoice = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert!(!format!("{c:?}").contains("0123"));
    }
}
