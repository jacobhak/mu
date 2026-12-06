//! A custom endpoint as the panel reads and writes it: the fields it edits, and what it only carries.
//! The host's own definition type holds more than the panel shows, so the rest crosses as an opaque
//! map and comes back unchanged.

use mu_base::custom::{Rates, Reasoning, check_efforts, check_extra, default_efforts};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// How a stored credential reads back. It never holds the key, and a `!command` is its program only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum KeyStatus {
    None,
    /// A literal key the host holds.
    Stored,
    /// The name of an environment variable (without the `$`).
    Env(String),
    /// `!program …`, as `cmd_label` shows it.
    Command {
        label: String,
    },
}

/// The model fields the host keeps that the panel does not edit.
pub const OPAQUE_FIELDS: [&str; 4] = ["name", "images", "compat", "extra_body"];

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelDef {
    pub context_window: Option<u32>,
    pub max_tokens: Option<u32>,
    pub reasoning: Reasoning,
    pub efforts: Vec<String>,
    pub cost: Option<Rates>,
    pub extra_body_on: Map<String, Value>,
    pub extra_body_off: Map<String, Value>,
    /// `OPAQUE_FIELDS` as the host sent them; the panel hands them back as they are.
    pub opaque: Map<String, Value>,
}

impl ModelDef {
    /// A model nobody has configured yet: an effort ladder to start from, so `/thinking` has levels.
    pub fn with_effort_defaults() -> Self {
        Self { reasoning: Reasoning::Effort, efforts: default_efforts(), ..Self::default() }
    }

    /// The panel's own checks; the host checks the rest (`compat`) when it saves.
    pub fn validate(&self) -> Result<(), String> {
        for (label, v) in [("context_window", self.context_window), ("max_tokens", self.max_tokens)] {
            if v == Some(0) {
                return Err(format!("{label} must be positive"));
            }
        }
        if let (Some(w), Some(m)) = (self.context_window, self.max_tokens)
            && m > w
        {
            return Err(format!("max_tokens ({m}) exceeds context_window ({w})"));
        }
        if let Some(c) = &self.cost {
            c.validate().map_err(|e| format!("{e:#}"))?;
        }
        match self.reasoning {
            Reasoning::Effort if self.efforts.is_empty() => {
                return Err("reasoning = \"effort\" needs a nonempty `efforts` list".into());
            }
            Reasoning::Effort => check_efforts(&self.efforts).map_err(|e| format!("{e:#}"))?,
            _ if !self.efforts.is_empty() => {
                return Err("`efforts` only applies to reasoning = \"effort\"".into());
            }
            _ => {}
        }
        for (name, m) in [("extra_body_on", &self.extra_body_on), ("extra_body_off", &self.extra_body_off)] {
            check_extra(name, m).map_err(|e| format!("{e:#}"))?;
        }
        match self.reasoning {
            Reasoning::Template => {
                if self.extra_body_on.is_empty() || self.extra_body_off.is_empty() {
                    return Err("reasoning = \"template\" needs nonempty `extra_body_on` and `extra_body_off`".into());
                }
                if self.extra_body_on == self.extra_body_off {
                    return Err("`extra_body_on` and `extra_body_off` must differ".into());
                }
            }
            Reasoning::None if !self.extra_body_on.is_empty() || !self.extra_body_off.is_empty() => {
                return Err("`extra_body_on`/`extra_body_off` need reasoning = \"template\" or \"effort\"".into());
            }
            _ => {}
        }
        Ok(())
    }
}

/// A custom endpoint's definition, without its id (the key it is stored under).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EndpointDef {
    /// Empty when it has none.
    pub label: String,
    pub base_url: String,
    /// Takes no key at all.
    pub keyless: bool,
    pub discover: bool,
    pub models: BTreeMap<String, ModelDef>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_checks_its_own_fields() {
        let ok = ModelDef::with_effort_defaults();
        assert_eq!(ok.validate(), Ok(()));
        let zero = ModelDef { context_window: Some(0), ..ModelDef::default() };
        assert_eq!(zero.validate(), Err("context_window must be positive".into()));
        let big = ModelDef { context_window: Some(8), max_tokens: Some(9), ..ModelDef::default() };
        assert!(big.validate().unwrap_err().contains("exceeds"));
        let stray = ModelDef { efforts: vec!["low".into()], ..ModelDef::default() };
        assert!(stray.validate().unwrap_err().contains("only applies"));
        let backwards = ModelDef { efforts: vec!["high".into(), "low".into()], ..ModelDef::with_effort_defaults() };
        assert!(backwards.validate().unwrap_err().contains("ascending"));
    }

    #[test]
    fn a_key_status_holds_no_key_and_crosses_the_wire() {
        for s in [
            KeyStatus::None,
            KeyStatus::Stored,
            KeyStatus::Env("A_KEY".into()),
            KeyStatus::Command { label: "!pass …".into() },
        ] {
            let back: KeyStatus = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
            assert_eq!(back, s);
        }
    }
}
