//! Signing in to an OAuth MCP server in the TUI: `mu_front::flow::mcp_login` is the flow, this
//! starts it, routes its pushes and keys, and the effects run in `App::run_effects`.

use super::*;
use crate::host::mcp_login::{self as host, Done, Notice, Url};
use crate::keymap::{self, KeymapExt as _};
use crossterm::event::KeyEvent;

impl App {
    /// Whether a sign-in waits; the composer is locked to it meanwhile.
    pub(super) fn mcp_login_typing(&self) -> bool {
        self.flows.mcp_login().is_some()
    }

    /// `/mcp login <name>`: starts the sign-in of a configured server,
    /// here or on a remote host.
    pub(super) fn run_mcp_login(&mut self, name: &str) {
        let name = name.to_string();
        self.host_call(crate::host::mcp::MCP_NAMES, &(), move |app, r: Result<Vec<String>, String>| {
            if !r.unwrap_or_default().contains(&name) {
                return app.error(&format!("no MCP server `{name}` is configured"));
            }
            app.start_mcp_login(name);
        });
    }

    fn start_mcp_login(&mut self, name: String) {
        if let Some(f) = self.flows.mcp_login() {
            let waiting = f.name.clone();
            return self.notice(&format!(
                "a sign-in to mcp:{waiting} is already waiting: paste its redirect URL, or press {}",
                self.keys.label(&keymap::WIZARD_CANCEL)
            ));
        }
        self.flows.mcp_login_seq += 1;
        let fx = self.flows.active.begin_mcp_login(self.flows.mcp_login_seq, name);
        self.run_effects(fx);
    }

    /// A value the host pushed for the sign-in: its URL, a line it reports, or its end.
    pub(super) fn on_mcp_login_pushed(&mut self, p: crate::host::Pushed) {
        let fx = match p.name.as_str() {
            host::URL => match serde_json::from_value::<Url>(p.data) {
                Ok(u) => self.flows.active.mcp_login_url(u.flow, &u.url, &self.keys),
                Err(_) => return,
            },
            host::NOTICE => match serde_json::from_value::<Notice>(p.data) {
                Ok(n) => self.flows.active.mcp_login_notice(n.flow, &n.text),
                Err(_) => return,
            },
            host::DONE => match serde_json::from_value::<Done>(p.data) {
                Ok(d) => self.flows.active.mcp_login_done(d.flow, d.error.map_or(Ok(()), Err)),
                Err(_) => return,
            },
            _ => return,
        };
        self.run_effects(fx);
    }

    /// Keys the redirect-URL input takes before the composer. True when handled.
    pub(super) fn mcp_login_key(&mut self, k: KeyEvent) -> bool {
        if self.keys.hit_event(&keymap::WIZARD_CANCEL, &k) {
            let fx = self.flows.active.mcp_login_cancel();
            self.run_effects(fx);
            return true;
        }
        if self.keys.hit_event(&keymap::SUBMIT, &k) {
            self.send_mcp_redirect();
            return true;
        }
        false
    }

    /// Enter in the redirect-URL input: the bridge takes the text. The composer is cleared and stays
    /// locked until the sign-in ends.
    fn send_mcp_redirect(&mut self) {
        let text = self.prompt.composer.secret_text().expose().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.prompt.composer.take_secret();
        let fx = self.flows.active.mcp_login_paste(text);
        self.run_effects(fx);
    }
}
