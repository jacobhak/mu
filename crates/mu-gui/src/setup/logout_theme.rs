//! `/logout` and `/theme`: the keys and the sign-in to remove, and the themes to preview, as the TUI does them.
use super::{Act, Ask, Pending, Pick, Setup, Then, login};
use crate::theme::{self, Theme};
use crate::ux::Confirmed;
use crate::views::setup::themes;
use mu_base::chatgpt::PROVIDER_ID;
use mu_front::flow::chatgpt;
use mu_front::host::decode;
use mu_front::host::keys::{KeyInfo, LOGOUT_LIST, LogoutList, REMOVE_KEY, TargetKind};
use mu_front::keymap::Keymap;
use serde_json::Value;
use std::rc::Rc;

/// What a removed key says, kept with the call that removes it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Removing {
    label: String,
    id: String,
    custom: bool,
    /// The key routed chat, so its models now require a configured gateway without it.
    was_chat: bool,
}

impl Setup {
    /// `/logout`: the stored keys and the ChatGPT sign-in.
    pub(super) fn logout_list(&mut self) -> Vec<Act> {
        self.ask(Pending::Logout, LOGOUT_LIST, Value::Null)
    }

    pub(super) fn logout_listed(&mut self, r: Result<Value, String>) -> Vec<Act> {
        let list = match decode::<LogoutList>(r) {
            Ok(l) => l,
            Err(e) => return self.fail(e),
        };
        let mut acts: Vec<Act> = list.error.into_iter().map(Act::Fail).collect();
        if list.rows.is_empty() {
            acts.push(Act::Say("no API keys are stored; /login adds one".into()));
            return acts;
        }
        let mut ids = Vec::new();
        let rows = list
            .rows
            .into_iter()
            .map(|r| {
                let chatgpt = r.id == PROVIDER_ID;
                ids.push(r.id);
                if chatgpt {
                    login::row("ChatGPT sign-in", "sign out and revoke", false)
                } else {
                    login::row(&r.label, "remove this key", false)
                }
            })
            .collect();
        self.show(login::logout(rows, None), Pick::Logout(ids));
        acts
    }

    /// A row is removed at once: the sign-in is signed out, a key is looked up and removed.
    pub(super) fn logout_pick(&mut self, id: String) -> Vec<Act> {
        if id == PROVIDER_ID {
            return self.ask_sign_out();
        }
        self.target_call(id.clone(), Then::Remove(id))
    }

    /// The alert for the key `target`, unless it takes none.
    pub(super) fn ask_remove_key(&mut self, target: KeyInfo) -> Vec<Act> {
        if target.keyless {
            return self.fail(format!(
                "{} takes no key, so there is none to remove; remove its definition with `mu providers rm {}`",
                target.label, target.id
            ));
        }
        let title = format!("Remove the {} key?", target.label);
        let detail = format!("The stored key is deleted. You enter it again to use {}.", target.label);
        self.ask_alert(Ask::RemoveKey(target), title, detail, "Remove Key")
    }

    /// The signed-in ChatGPT account is signed out.
    pub(super) fn sign_out(&mut self, _: Confirmed) -> Vec<Act> {
        self.apply(chatgpt::sign_out())
    }

    pub(super) fn remove_key(&mut self, target: KeyInfo, _: Confirmed) -> Vec<Act> {
        let was_chat = target.kind == TargetKind::Provider && target.stored_chat == Some(true);
        let removing = Removing {
            label: target.label.clone(),
            id: target.id.clone(),
            custom: target.kind == TargetKind::Custom,
            was_chat,
        };
        self.ask(Pending::RemoveKey(removing), REMOVE_KEY, Value::String(target.id))
    }

    pub(super) fn key_removed(&mut self, k: Removing, r: Result<Value, String>) -> Vec<Act> {
        let Removing { label, id: provider, custom, was_chat } = k;
        match decode::<bool>(r) {
            Ok(true) if custom => vec![
                Act::Say(format!("Removed the {label} key; {provider}/* models now need a key (/login {provider})")),
                Act::RefreshModel,
            ],
            Ok(true) if was_chat => vec![
                Act::Say(format!("Removed the {label} key; {provider}/* models now require a configured gateway")),
                Act::RefreshModel,
            ],
            Ok(true) => vec![Act::Say(format!("Removed the {label} key"))],
            Ok(false) => vec![Act::Say(format!("No {label} key is stored"))],
            Err(e) => self.fail(format!("Could not remove the {label} key: {e}")),
        }
    }

    /// The keymap the panel reads its keys with, after Settings changed a key.
    pub fn keys_are(&mut self, keys: Rc<Keymap>) {
        self.keys = keys;
    }

    /// The app's theme now, which `/theme` marks and Esc restores.
    pub fn theme_is(&mut self, name: &'static str) {
        self.theme_now = name;
    }

    /// `/theme`: the themes, with the highlighted one applied to the window as the highlight moves.
    pub(super) fn start_theme(&mut self) -> Vec<Act> {
        self.host = None;
        let names = theme::palette_names();
        let rows = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let now = *name == self.theme_now;
                let tone = if Theme::build(i).dark { "dark" } else { "light" };
                let detail = if now { format!("{tone} · bundled · current") } else { format!("{tone} · bundled") };
                login::row(name, &detail, now)
            })
            .collect();
        let at = names.iter().position(|n| *n == self.theme_now).unwrap_or(0);
        self.show(themes::picker(rows, at), Pick::Themes { names, original: self.theme_now });
        Vec::new()
    }

    /// Whether the window behind the panel is dimmed: not for the theme picker, whose preview must be true.
    pub fn scrim(&self) -> bool {
        !matches!(self.pick, Some(Pick::Themes { .. }))
    }

    /// The theme the highlight is on, to preview.
    pub(super) fn theme_preview(&self) -> Vec<Act> {
        match (&self.pick, &self.screen) {
            (Some(Pick::Themes { names, .. }), Some(super::Panel::List(l))) => {
                names.get(l.selected).map(|n| Act::Theme(n)).into_iter().collect()
            }
            _ => Vec::new(),
        }
    }
}
