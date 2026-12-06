//! `/web` (table row "/web"): the stored search choice and which keys it could use.

use mu_base::web_search::WebSearch;
use serde::{Deserialize, Serialize};

pub const WEB_STATE: &str = "web_state";
pub const SET_WEB: &str = "set_web";

/// What the wizard starts from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WebState {
    pub current: Option<WebSearch>,
    /// The ids that have a stored key.
    pub keys: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::web_search::SearchBackend;

    #[test]
    fn the_state_survives_the_wire() {
        let s = WebState {
            current: Some(WebSearch::keyless(SearchBackend::Exa, "2026-01-01T00:00:00Z".into())),
            keys: vec!["exa".into()],
        };
        let back: WebState = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
