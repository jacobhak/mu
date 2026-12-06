//! `/web` (table row "/web"): the stored search choice and which keys it could use.

use super::local::{Local, Registry};
use super::{Answer, ready};
use mu_provider::auth::web::WebSearch;
use std::rc::Rc;

pub use mu_front::host::web::{SET_WEB, WEB_STATE, WebState};

pub(super) fn register(r: &mut Registry) {
    r.add(WEB_STATE, web_state);
    r.add(SET_WEB, set_web);
}

fn web_state(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let store = l.providers.store();
        Ok(WebState { current: store.web(), keys: store.list().into_iter().map(|(p, _)| p).collect() })
    })
}

fn set_web(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |w: WebSearch| l.providers.store().set_web(Some(w)).map_err(|e| e.to_string()))
}
