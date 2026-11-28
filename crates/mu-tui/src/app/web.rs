//! The `/web` setup: `mu_front::flow::web` is the flow; the app starts it from the state the host
//! reads and carries out its effects (`App::run_effects`). It opens from `/web`, or when the model
//! calls `web_search` with no backend chosen (then the call waits for the outcome).

use super::*;
use crate::host::web::WebState;

impl App {
    /// `reply` is the waiting `web_search` call, told whether web search is now ready.
    pub(super) fn start_web_wizard(&mut self, reply: Option<tokio::sync::oneshot::Sender<bool>>) {
        self.host_call(host::web::WEB_STATE, &(), move |app, r: Result<WebState, String>| {
            let state = r.unwrap_or_else(|e| {
                app.error(&format!("could not read the web search choice: {e}"));
                WebState::default()
            });
            app.flows.web_seq += 1;
            let fx = app.flows.active.begin_web(app.flows.web_seq, state);
            // A setup it displaced releases its waiting call before the new one takes its place.
            app.run_effects(fx);
            if reply.is_some() {
                app.flows.web_waiter = reply;
            }
            let fx = app.flows.active.web_show();
            app.run_effects(fx);
        });
    }

    pub(super) fn on_web_pick(&mut self, row: Option<usize>) {
        let fx = self.flows.active.web_pick(row);
        self.run_effects(fx);
    }

    /// The key flow the setup started ended.
    pub(super) fn web_key_done(&mut self, saved: bool) {
        let fx = self.flows.active.web_key_done(saved);
        self.run_effects(fx);
    }
}
