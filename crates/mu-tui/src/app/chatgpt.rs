//! Sign in with ChatGPT in the TUI: the browser flow with its pasted-redirect fallback, the
//! sign-out, and the `/login` row. The protocol and the rules for saving live in
//! `mu_provider::auth::chatgpt`; this file drives them and shows the results.

use super::*;
use crate::host::chatgpt::{self as host, Done, Notice, Url};
use crate::host::keys::ChatgptLabel;
use crate::keymap::{self, KeymapExt as _};
use crate::widgets::overlay::{KeyOption, LoginTarget};
use crate::widgets::picker::Picker;
use crate::widgets::select::{Item, Select};
use crossterm::event::KeyEvent;
use mu_front::flow::chatgpt;
use mu_provider::auth::chatgpt::{LABEL, PROVIDER_ID};

/// `openai-chatgpt`, or its `chatgpt` alias.
pub(super) fn is_chatgpt(id: &str) -> bool {
    matches!(id, PROVIDER_ID | "chatgpt")
}

/// The `/login` row for the ChatGPT sign-in and its status.
pub(super) fn login_item(account: Option<&ChatgptLabel>) -> (Item, LoginTarget) {
    let detail = match account {
        Some(a) if a.plan_usage => format!("signed in as {} · chat on your plan", a.label),
        Some(a) if a.signed_in => "signed in · plan usage not enabled".into(),
        _ => "not signed in".into(),
    };
    (Item { label: "Continue with ChatGPT".into(), detail }, LoginTarget::ChatGpt)
}

/// The ChatGPT menu for a saved account: sign in (again), sign out when signed in, forget the
/// registration to use another account, or cancel.
pub(super) fn chatgpt_menu(signed_in: bool) -> Vec<(Item, KeyOption)> {
    let mut rows = vec![(
        Item {
            label: if signed_in { "Sign in again" } else { "Sign in" }.into(),
            detail: "reauthorize this mu's registration".into(),
        },
        KeyOption::SignIn,
    )];
    if signed_in {
        rows.push((
            Item { label: "Sign out".into(), detail: "drop the tokens and revoke them".into() },
            KeyOption::SignOut,
        ));
    }
    rows.push((
        Item {
            label: "Use a different ChatGPT account".into(),
            detail: "forget this registration, then sign in".into(),
        },
        KeyOption::Forget,
    ));
    rows.push((Item { label: "Cancel".into(), detail: "nothing changes".into() }, KeyOption::Cancel));
    rows
}

/// The picker's marker for a model that runs natively: the ChatGPT plan, or the API key.
pub(super) fn native_label(provider: &str) -> &'static str {
    if provider == PROVIDER_ID { LABEL } else { "key" }
}

impl App {
    /// Whether a ChatGPT sign-in is waiting; the composer is locked to it meanwhile.
    pub(super) fn chatgpt_typing(&self) -> bool {
        self.flows.chatgpt().is_some()
    }

    /// Starts the browser sign-in, as `/login chatgpt` and the `/login` row do.
    pub(super) fn start_chatgpt(&mut self) {
        if self.chatgpt_typing() {
            return self.notice(&format!(
                "a ChatGPT sign-in is already waiting: paste its redirect URL, or press {}",
                self.keys.label(&keymap::WIZARD_CANCEL)
            ));
        }
        self.flows.chatgpt_seq += 1;
        let fx = self.flows.active.begin_chatgpt(self.flows.chatgpt_seq);
        self.run_effects(fx);
    }

    /// A value the host pushed for the sign-in: its URL, a line it reports, or its end.
    pub(super) fn on_chatgpt_pushed(&mut self, p: crate::host::Pushed) {
        let fx = match p.name.as_str() {
            host::URL => match serde_json::from_value::<Url>(p.data) {
                Ok(u) => self.flows.active.chatgpt_url(u.flow, &u.url, &self.keys),
                Err(_) => return,
            },
            host::NOTICE => match serde_json::from_value::<Notice>(p.data) {
                Ok(n) => self.flows.active.chatgpt_notice(n.flow, &n.text),
                Err(_) => return,
            },
            host::DONE => match serde_json::from_value::<Done>(p.data) {
                Ok(d) => self.flows.active.chatgpt_done(d.flow, d.error.map_or(Ok(()), Err)),
                Err(_) => return,
            },
            _ => return,
        };
        self.run_effects(fx);
    }

    /// Keys the redirect-URL input takes before the composer. True when handled.
    pub(super) fn chatgpt_key(&mut self, k: KeyEvent) -> bool {
        if self.keys.hit_event(&keymap::WIZARD_CANCEL, &k) {
            let fx = self.flows.active.chatgpt_cancel();
            self.run_effects(fx);
            return true;
        }
        if self.keys.hit_event(&keymap::SUBMIT, &k) {
            self.send_redirect();
            return true;
        }
        false
    }

    /// Enter in the redirect-URL input: the host takes the text. The composer is cleared and stays
    /// locked until the sign-in ends.
    fn send_redirect(&mut self) {
        let text = self.prompt.composer.secret_text().expose().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.prompt.composer.take_secret();
        let fx = self.flows.active.chatgpt_paste(text);
        self.run_effects(fx);
    }

    #[cfg(test)]
    pub(super) fn on_chatgpt_done(&mut self, flow: u64, r: Result<(), String>) {
        let fx = self.flows.active.chatgpt_done(flow, r);
        self.run_effects(fx);
    }

    /// The `/login` row: signs in when no account is saved, else opens the ChatGPT menu (signed in or not).
    pub(super) fn chatgpt_row(&mut self) {
        self.host_call(host::CHATGPT_STATUS, &(), |app, r: Result<Option<bool>, String>| match r {
            Ok(Some(signed_in)) => {
                let pick = Picker::from_rows(chatgpt_menu(signed_in), |items| Select::new("ChatGPT sign-in", items));
                app.open_overlay(Overlay::KeyChoice { pick, provider: PROVIDER_ID.into() });
            }
            Ok(None) => app.start_chatgpt(),
            Err(e) => app.error(&e),
        });
    }

    /// What the ChatGPT menu chose.
    pub(super) fn on_chatgpt_choice(&mut self, choice: KeyOption) {
        match choice {
            KeyOption::SignIn => self.start_chatgpt(),
            KeyOption::SignOut => self.chatgpt_sign_out(),
            KeyOption::Forget => self.chatgpt_forget(),
            _ => {}
        }
    }

    /// Drops the tokens now and revokes the refresh token in the background.
    pub(super) fn chatgpt_sign_out(&mut self) {
        self.run_effects(chatgpt::sign_out());
    }

    /// Forgets the registration, so the sign-in that follows may be another ChatGPT account.
    pub(super) fn chatgpt_forget(&mut self) {
        let fx = self.flows.active.chatgpt_forget();
        self.run_effects(fx);
    }

    #[cfg(test)]
    fn revoke_chatgpt(&mut self, revoke: Option<u64>) {
        self.run_effects(chatgpt::revoke(revoke));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::keys::tests::{in_local, press, test_app_with_commands, transcript_text};
    use crate::host::{Deferred, Pushed, local::LocalHost};
    use crossterm::event::KeyCode;
    use mu_provider::auth::chatgpt::{Account, DIRECT_SCOPE, Tokens};
    use std::time::Duration;
    use tokio::sync::mpsc::UnboundedReceiver;

    struct Rig {
        app: App,
        ui: UnboundedReceiver<UiMsg>,
        pushed: UnboundedReceiver<Pushed>,
        _cmds: UnboundedReceiver<Command>,
        local: Rc<crate::host::local::Local>,
    }

    /// An app whose host is the local one, or the local one wrapped in `Deferred`.
    fn rig(deferred: bool) -> Rig {
        let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-chatgpt-ui-history"));
        let (ui_tx, ui) = tokio::sync::mpsc::unbounded_channel();
        app.ui_tx = ui_tx;
        let host =
            LocalHost::new(app.services.providers.clone(), app.ctx.clone(), app.plugins.clone(), app.cwd.clone());
        let local = host.local();
        app.host = if deferred { Rc::new(Deferred(host)) } else { Rc::new(host) };
        let pushed = app.host.pushed().unwrap();
        Rig { app, ui, pushed, _cmds, local }
    }

    impl Rig {
        async fn pump(&mut self, done: impl Fn(&App) -> bool) {
            let Rig { app, ui, pushed, .. } = self;
            let waited = tokio::time::timeout(Duration::from_secs(10), async {
                while !done(app) {
                    tokio::select! {
                        Some(m) = ui.recv() => app.on_ui(m),
                        Some(p) = pushed.recv() => app.on_pushed(p),
                    }
                }
            })
            .await;
            assert!(waited.is_ok(), "timed out; the transcript says:\n{}", transcript_text(app));
        }
    }

    /// Runs `check` once with the local host and once with a deferred one.
    fn on_both_hosts<F: std::future::Future<Output = ()>>(check: impl Fn(Rig) -> F) {
        for deferred in [false, true] {
            in_local(check(rig(deferred)));
        }
    }

    fn save_account(app: &App, a: Account) {
        app.services.providers.store().chatgpt_save(a).unwrap();
    }

    #[test]
    fn the_login_row_opens_the_menu_of_a_saved_account() {
        on_both_hosts(|mut r| async move {
            save_account(&r.app, account(false, false));
            r.app.chatgpt_row();
            r.pump(|app| app.dialogs.shown.is_some()).await;
            assert!(matches!(r.app.dialogs.shown, Some(Overlay::KeyChoice { .. })));
        });
    }

    #[test]
    fn a_sign_out_without_an_account_says_so() {
        on_both_hosts(|mut r| async move {
            r.app.chatgpt_sign_out();
            r.pump(|app| transcript_text(app).contains("not signed in with ChatGPT")).await;
        });
    }

    #[test]
    fn forgetting_a_registration_names_it_and_starts_a_sign_in() {
        on_both_hosts(|mut r| async move {
            save_account(&r.app, account(false, false));
            r.app.chatgpt_forget();
            r.pump(|app| app.flows.chatgpt().is_some()).await;
            let t = transcript_text(&r.app);
            assert!(t.contains("forgot the ChatGPT registration (me@example.com)"), "{t}");
            assert!(r.app.services.providers.store().chatgpt_account().is_none());
        });
    }

    #[test]
    fn revoking_an_unknown_sign_in_is_reported() {
        on_both_hosts(|mut r| async move {
            r.app.revoke_chatgpt(Some(u64::MAX));
            r.pump(|app| transcript_text(app).contains("could not confirm")).await;
            assert!(transcript_text(&r.app).contains("no ChatGPT sign-in to revoke"));
        });
    }

    #[test]
    fn a_finished_sign_in_is_saved_by_the_host() {
        on_both_hosts(|mut r| async move {
            let mut a = account(true, true);
            if let Some(t) = a.tokens.as_mut() {
                t.access_token = "acc-test-0123456789".into();
                t.refresh_token = "ref-test-0123456789".into();
                t.id_token = "id-test-0123456789".into();
            }
            r.app.flows.active = FlowSlot::Chatgpt(chatgpt::Flow::new(4));
            let _ = r.app.flows.active.reply(mu_front::flow::Tag::owned(4, 1), Ok(serde_json::json!({"flow": 4})));
            crate::host::chatgpt::finish_for_test(&r.local, 4, a);
            r.app.on_chatgpt_done(4, Ok(()));
            r.pump(|app| transcript_text(app).contains("Manage usage")).await;
            let t = transcript_text(&r.app);
            assert!(t.contains(&format!("signed in as me@example.com; {PROVIDER_ID}/* models now run")), "{t}");
            assert!(r.app.services.providers.store().chatgpt_account().is_some_and(|a| a.signed_in()));
            // A second save has nothing to save.
            r.app.flows.active = FlowSlot::Chatgpt(chatgpt::Flow::new(4));
            let _ = r.app.flows.active.reply(mu_front::flow::Tag::owned(4, 1), Ok(serde_json::json!({"flow": 4})));
            r.app.on_chatgpt_done(4, Ok(()));
            r.pump(|app| transcript_text(app).contains("no finished ChatGPT sign-in")).await;
        });
    }

    #[test]
    fn a_sign_in_shows_its_url_takes_a_paste_and_is_cancelled_on_the_host() {
        on_both_hosts(|mut r| async move {
            // A saved registration lets the callback listener use any free port.
            save_account(&r.app, account(false, false));
            r.app.start_chatgpt();
            r.pump(|app| transcript_text(app).contains("A browser should open")).await;
            assert!(r.app.typing(), "the composer is locked to the redirect URL");
            for c in "nope".chars() {
                r.app.on_terminal(press(KeyCode::Char(c), crossterm::event::KeyModifiers::NONE));
            }
            r.app.on_terminal(press(KeyCode::Enter, crossterm::event::KeyModifiers::NONE));
            r.pump(|app| transcript_text(app).contains("Paste the full address from the browser")).await;
            r.app.on_terminal(press(KeyCode::Esc, crossterm::event::KeyModifiers::NONE));
            assert!(r.app.flows.chatgpt().is_none());
            // The host ends the cancelled flow; its late result is ignored.
            let p = tokio::time::timeout(Duration::from_secs(10), r.pushed.recv()).await.unwrap().unwrap();
            assert_eq!(p.name, crate::host::chatgpt::DONE);
            r.app.on_pushed(p);
            let t = transcript_text(&r.app);
            assert!(t.contains("sign-in cancelled; nothing changed") && !t.contains("did not finish"), "{t}");
        });
    }

    fn account(signed_in: bool, plan: bool) -> Account {
        let tokens = signed_in.then(|| Tokens {
            id_token: String::new(),
            access_token: String::new(),
            refresh_token: String::new(),
            refresh_at: 0,
            scopes: if plan { vec![DIRECT_SCOPE.into()] } else { vec![] },
        });
        Account {
            client_id: "oaiapp_test".into(),
            subject: "user-test".into(),
            email: Some("me@example.com".into()),
            tokens,
            added: "2026-01-01T00:00:00Z".into(),
        }
    }

    fn label(signed_in: bool, plan: bool) -> ChatgptLabel {
        ChatgptLabel {
            signed_in,
            plan_usage: signed_in && plan,
            label: "me@example.com".into(),
            added: "2026-01-01T00:00:00Z".into(),
        }
    }

    #[test]
    fn the_login_row_shows_each_status() {
        let detail = |a: Option<ChatgptLabel>| login_item(a.as_ref()).0.detail;
        assert_eq!(detail(None), "not signed in");
        assert_eq!(detail(Some(label(false, false))), "not signed in");
        assert_eq!(detail(Some(label(true, true))), "signed in as me@example.com · chat on your plan");
        assert_eq!(detail(Some(label(true, false))), "signed in · plan usage not enabled");
        let (item, target) = login_item(None);
        assert_eq!(item.label, "Continue with ChatGPT");
        assert_eq!(target, LoginTarget::ChatGpt);
    }

    #[test]
    fn the_chatgpt_menu_offers_a_different_account_with_or_without_a_sign_in() {
        let (items, options): (Vec<_>, Vec<_>) = chatgpt_menu(true).into_iter().unzip();
        assert_eq!(options, [KeyOption::SignIn, KeyOption::SignOut, KeyOption::Forget, KeyOption::Cancel]);
        assert_eq!(items[2].label, "Use a different ChatGPT account");
        let (items, options): (Vec<_>, Vec<_>) = chatgpt_menu(false).into_iter().unzip();
        assert_eq!(options, [KeyOption::SignIn, KeyOption::Forget, KeyOption::Cancel]);
        assert_eq!(items[0].label, "Sign in");
        assert_eq!(items[1].label, "Use a different ChatGPT account");
    }

    #[test]
    fn the_plan_and_the_key_markers_differ() {
        assert_eq!(native_label(PROVIDER_ID), "ChatGPT plan");
        assert_eq!(native_label("openai"), "key");
        assert!(is_chatgpt("chatgpt") && is_chatgpt(PROVIDER_ID) && !is_chatgpt("openai"));
    }
}
