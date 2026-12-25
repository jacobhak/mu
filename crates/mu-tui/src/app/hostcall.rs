//! Calling the host from the UI: the call goes out, and `then` runs with the reply, at once when the
//! host answered at once, otherwise from the event loop when the reply arrives.

use super::*;
use crate::host::{Answer, Pushed, decode, encode};
use serde::Serialize;
use serde::de::DeserializeOwned;

impl App {
    pub(super) fn host_call<A, R>(
        &mut self,
        name: &'static str,
        args: &A,
        then: impl FnOnce(&mut App, Result<R, String>) + 'static,
    ) where
        A: Serialize,
        R: DeserializeOwned + 'static,
    {
        match self.host.call(name, encode(args)) {
            Answer::Ready(r) => then(self, decode(r)),
            Answer::Pending(fut) => {
                let tx = self.ui_tx.clone();
                tokio::task::spawn_local(async move {
                    let r = decode(fut.await);
                    let _ = tx.send(UiMsg::Host(Box::new(move |app| then(app, r))));
                });
            }
        }
    }
}

impl App {
    /// A call a flow asked for: its answer goes back to the slot under `tag`, which drops it when
    /// that flow or step is over.
    pub(super) fn flow_call(&mut self, tag: FlowTag, name: &'static str, args: serde_json::Value) {
        match self.host.call(name, args) {
            Answer::Ready(r) => self.on_flow_reply(tag, r),
            Answer::Pending(fut) => {
                let tx = self.ui_tx.clone();
                tokio::task::spawn_local(async move {
                    let r = fut.await;
                    let _ = tx.send(UiMsg::Host(Box::new(move |app| app.on_flow_reply(tag, r))));
                });
            }
        }
    }

    pub(super) fn on_flow_reply(&mut self, tag: FlowTag, r: Result<serde_json::Value, String>) {
        // The answer to a custom panel's start that a newer start displaced is dropped.
        if mu_front::flow::custom::start_flow(tag.step, &tag.note)
            .is_some_and(|flow| flow != self.flows.custom_wizard_seq)
        {
            return;
        }
        let fx = self.flows.active.reply(tag, r);
        self.run_effects(fx);
    }

    /// A value the host sent unasked. Each surface that pushes adds an arm for its name.
    pub(super) fn on_pushed(&mut self, p: Pushed) {
        self.screen.dirty = true;
        #[allow(clippy::match_single_binding)]
        match p.name.as_str() {
            crate::host::chatgpt::URL | crate::host::chatgpt::NOTICE | crate::host::chatgpt::DONE => {
                self.on_chatgpt_pushed(p)
            }
            crate::host::mcp_login::URL | crate::host::mcp_login::NOTICE | crate::host::mcp_login::DONE => {
                self.on_mcp_login_pushed(p)
            }
            crate::host::gateway_login::GATEWAY_STEP => self.on_gateway_pushed(p),
            mu_base::lifecycle::SESSION_CHANGED => {
                if let Ok(row) = decode::<mu_base::lifecycle::SessionRow>(Ok(p.data)) {
                    self.membership_changed(&row);
                }
            }
            mu_base::dependencies::DEPENDENCY_STEP => {
                if let Ok(step) = decode::<mu_base::dependencies::Step>(Ok(p.data)) {
                    let fx = self.flows.dependencies.as_mut().map_or_else(Vec::new, |f| f.step(step));
                    self.run_dependency_wants(fx);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::{test_app_with_commands, transcript_text};

    #[test]
    fn an_unknown_call_is_the_error_of_the_reply() {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-hostcall-c"));
        app.host_call("no-such-call", &(), |app, r: Result<(), String>| app.error(&r.unwrap_err()));
        assert!(transcript_text(&app).contains("the host has no call no-such-call"));
    }

    #[test]
    fn an_unknown_slash_command_and_skill_are_reported() {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-hostcall-d"));
        app.submit("/nosuch".into(), false);
        app.submit("/skill:nope".into(), false);
        let t = transcript_text(&app);
        assert!(t.contains("unknown command /nosuch"), "{t}");
        assert!(t.contains("unknown skill nope"), "{t}");
    }

    #[test]
    fn skills_and_plugins_list_what_the_host_has() {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-hostcall-e"));
        app.cmd_skills("");
        app.cmd_plugins("");
        let t = transcript_text(&app);
        assert!(t.contains("no skills") && t.contains("no plugins"), "{t}");
    }
}
