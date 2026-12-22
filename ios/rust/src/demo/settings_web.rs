use mu_base::web_search::WebSearch;
use mu_front::host::web::{SET_WEB, WEB_STATE, WebState};
use serde::Deserialize;
use serde_json::{Value, json};

use super::host_settings::Answered;

#[derive(Default)]
pub(super) struct Sample {
    state: WebState,
}

impl Sample {
    pub(super) fn set_stored_keys(&mut self, keys: Vec<String>) {
        self.state.keys = keys;
    }

    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        Some(match name {
            WEB_STATE => match <()>::deserialize(args) {
                Ok(()) => Answered::ok(json!(self.state)),
                Err(error) => Answered::err(format!("bad arguments: {error}")),
            },
            SET_WEB => match WebSearch::deserialize(args) {
                Ok(choice) => {
                    self.state.current = Some(choice);
                    Answered::ok(Value::Null)
                }
                Err(error) => Answered::err(format!("bad arguments: {error}")),
            },
            _ => return None,
        })
    }
}
