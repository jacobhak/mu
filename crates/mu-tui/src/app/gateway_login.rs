//! Signing in to the providers a gateway plugin serves, from `/login`. The agent's host runs the plugin's
//! program in a hidden pty and pushes its steps; `mu_front::flow::gateway` is the flow, shown on the
//! ChatGPT sign-in's screen. The program runs on the agent's host, so this works against a remote agent.

use super::*;
use crate::host::gateway_login::{GatewayStep, LoginRow};
use crate::keymap::{self, KeymapExt as _};
use crate::widgets::overlay::LoginTarget;
use crate::widgets::select::Item;
use crossterm::event::KeyEvent;

/// The `/login` rows for the gateway's sign-ins.
pub(super) fn login_items(rows: Vec<LoginRow>) -> Vec<(Item, LoginTarget)> {
    rows.into_iter()
        .map(|r| {
            let item = Item { label: r.label, detail: "signs in here, through the gateway".into() };
            (item, LoginTarget::Gateway(r.id))
        })
        .collect()
}

impl App {
    /// Whether a gateway sign-in waits for an answer; the composer is locked to it meanwhile.
    pub(super) fn gateway_typing(&self) -> bool {
        self.flows.active.gateway().is_some()
    }

    /// Runs the gateway plugin's sign-in for `provider` (`None`: the program asks which).
    pub(super) fn start_gateway_login(&mut self, provider: Option<String>) {
        if self.gateway_typing() {
            return self.notice(&format!(
                "a sign-in is already waiting: answer it, or press {}",
                self.keys.label(&keymap::WIZARD_CANCEL)
            ));
        }
        self.flows.gateway_seq += 1;
        let fx = self.flows.active.begin_gateway(self.flows.gateway_seq, provider);
        self.run_effects(fx);
    }

    /// A step the sign-in's program pushed.
    pub(super) fn on_gateway_pushed(&mut self, p: crate::host::Pushed) {
        let Ok(step) = serde_json::from_value::<GatewayStep>(p.data) else { return };
        let fx = self.flows.active.gateway_step(step, &self.keys);
        self.run_effects(fx);
    }

    /// Keys the sign-in's prompt takes before the composer. True when handled.
    pub(super) fn gateway_key(&mut self, k: KeyEvent) -> bool {
        if self.keys.hit_event(&keymap::WIZARD_CANCEL, &k) {
            let fx = self.flows.active.gateway_cancel();
            self.run_effects(fx);
            return true;
        }
        if self.keys.hit_event(&keymap::SUBMIT, &k) {
            let text = self.prompt.composer.secret_text().expose().trim().to_string();
            self.prompt.composer.take_secret();
            let fx = self.flows.active.gateway_text(&text);
            self.run_effects(fx);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::keys::tests::{in_local, press, test_app_with_commands, transcript_text};
    use crate::host::gateway_login as host;
    use crate::host::models::REFRESH_SOURCE;
    use crate::host::{Answer, Host, HostInfo, Pushed};
    use crossterm::event::{KeyCode, KeyModifiers};
    use serde_json::{Value, json};
    use std::cell::RefCell;

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;

    /// A host that answers each call from a table and records the calls.
    struct Fake {
        info: HostInfo,
        remote: bool,
        calls: Calls,
        gateway: Result<Value, String>,
    }

    impl Host for Fake {
        fn info(&self) -> &HostInfo {
            &self.info
        }

        fn is_remote(&self) -> bool {
            self.remote
        }

        fn call(&self, name: &str, args: Value) -> Answer {
            self.calls.borrow_mut().push((name.to_string(), args));
            Answer::Ready(match name {
                "key_rows" => Ok(json!({
                    "rows": [{
                        "id": "anthropic", "label": "Anthropic", "kind": "Provider", "env_hint": "ANTHROPIC_API_KEY",
                        "stored": false, "env_set": false, "routes_chat": false
                    }],
                    "chatgpt": null, "customs": [], "error": null
                })),
                host::GATEWAY_LOGINS => Ok(json!([
                    {"id": "anthropic", "label": "Claude Pro/Max (omp)"},
                    {"id": null, "label": "Another provider (omp)"}
                ])),
                host::GATEWAY_LOGIN | host::GATEWAY_LOGIN_INPUT | host::GATEWAY_LOGIN_CANCEL => self.gateway.clone(),
                REFRESH_SOURCE => Ok(Value::Null),
                other => Err(format!("unexpected call {other}")),
            })
        }

        fn pushed(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<Pushed>> {
            None
        }
    }

    fn app_with(remote: bool, gateway: Result<Value, String>) -> (App, Calls) {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-gateway-login-history"));
        let calls = Rc::new(RefCell::new(Vec::new()));
        app.host = Rc::new(Fake { info: HostInfo::default(), remote, calls: calls.clone(), gateway });
        (app, calls)
    }

    fn names(calls: &Calls) -> Vec<String> {
        calls.borrow().iter().map(|(n, _)| n.clone()).collect()
    }

    fn push(app: &mut App, step: Value) {
        app.on_pushed(Pushed { name: host::GATEWAY_STEP.into(), data: step });
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_terminal(press(KeyCode::Char(c), KeyModifiers::NONE));
        }
    }

    #[test]
    fn the_gateways_providers_are_login_rows_after_the_chatgpt_row() {
        let (mut app, _) = app_with(false, Err(String::new()));
        let rows = app.api_key_rows();
        let labels: Vec<&str> = rows.iter().map(|(i, _)| i.label.as_str()).collect();
        assert_eq!(labels[0], "Continue with ChatGPT");
        assert_eq!(&labels[1..3], ["Claude Pro/Max (omp)", "Another provider (omp)"]);
        assert_eq!(rows[1].1, LoginTarget::Gateway(Some("anthropic".into())));
        assert_eq!(rows[2].1, LoginTarget::Gateway(None));
        assert!(matches!(rows[3].1, LoginTarget::ApiKey(_)), "the key rows follow");
    }

    #[test]
    fn a_remote_host_offers_the_gateway_sign_in_too() {
        let (mut app, calls) = app_with(true, Err(String::new()));
        in_local(async {
            let rows = app.api_key_rows();
            assert!(rows.iter().any(|(_, t)| matches!(t, LoginTarget::Gateway(_))));
            assert!(names(&calls).contains(&host::GATEWAY_LOGINS.to_string()));
        });
    }

    #[test]
    fn a_plugin_that_cannot_name_the_program_is_reported_and_the_composer_stays_free() {
        let (mut app, calls) = app_with(true, Err("no gateway: nothing installed".into()));
        in_local(async {
            app.start_gateway_login(Some("anthropic".into()));
            assert_eq!(calls.borrow().last().unwrap().1, json!("anthropic"));
            assert!(!app.gateway_typing());
            assert!(transcript_text(&app).contains("cannot start the sign-in: no gateway: nothing installed"));
        });
    }

    #[test]
    fn steps_show_on_the_sign_in_screen_and_an_answer_goes_to_the_host() {
        let (mut app, calls) = app_with(true, Ok(Value::Null));
        in_local(async {
            app.start_gateway_login(None);
            assert!(app.gateway_typing(), "the composer is locked to the sign-in");
            push(&mut app, json!({"Url": "https://auth.example/a"}));
            assert!(transcript_text(&app).contains("A browser should open to sign in"));
            push(&mut app, json!({"Prompt": {"label": "Paste the authorization code:", "secret": false}}));
            type_text(&mut app, "abc");
            app.on_terminal(press(KeyCode::Enter, KeyModifiers::NONE));
            let sent = calls.borrow().iter().find(|(n, _)| n == host::GATEWAY_LOGIN_INPUT).map(|(_, a)| a.clone());
            assert_eq!(sent, Some(json!({"text": "abc"})));
        });
    }

    #[test]
    fn a_finished_sign_in_refreshes_the_gateway_models_and_says_so() {
        let (mut app, calls) = app_with(false, Ok(Value::Null));
        in_local(async {
            app.start_gateway_login(None);
            push(&mut app, json!({"Done": {"Ok": null}}));
            assert!(!app.gateway_typing());
            assert_eq!(calls.borrow().last().unwrap(), &(REFRESH_SOURCE.to_string(), json!("gateway")));
            assert!(transcript_text(&app).contains("signed in; /switch lists the gateway's models"));
        });
    }

    #[test]
    fn a_failed_sign_in_says_why_and_refreshes_nothing() {
        let (mut app, calls) = app_with(false, Ok(Value::Null));
        in_local(async {
            app.start_gateway_login(None);
            push(&mut app, json!({"Done": {"Err": "Login failed: nope"}}));
            assert!(transcript_text(&app).contains("Login failed: nope"));
            assert!(!names(&calls).contains(&REFRESH_SOURCE.to_string()));
        });
    }

    #[test]
    fn esc_stops_the_program_on_the_host_and_its_late_end_is_ignored() {
        let (mut app, calls) = app_with(false, Ok(Value::Null));
        in_local(async {
            app.start_gateway_login(None);
            app.on_terminal(press(KeyCode::Esc, KeyModifiers::NONE));
            assert!(!app.gateway_typing());
            assert!(names(&calls).contains(&host::GATEWAY_LOGIN_CANCEL.to_string()));
            push(&mut app, json!({"Done": {"Err": "the sign-in was cancelled"}}));
            assert!(!transcript_text(&app).contains("the sign-in was cancelled"));
        });
    }
}
