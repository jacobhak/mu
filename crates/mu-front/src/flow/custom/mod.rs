//! The custom endpoints panel in the slot: asks the host which ids are taken (or for the endpoint being
//! edited), then drives `Panel`, whose screens come back as `Screen::Custom` and whose answers are
//! picks, typed text and the key in the masked composer. Only Save writes, by a call that outlives the
//! flow; every other way out writes nothing and gives the composer back its text. A typed key stays in
//! the composer's masked input and in the panel's draft; the host registers it for redaction when it
//! checks it.

pub mod panel;

use super::{Args, Effect, Screen, Tag};
use crate::host::custom::{CUSTOM_ENV, CUSTOM_FETCH, CUSTOM_GET, CUSTOM_OPEN, CUSTOM_SAVE, Edit, Open, Outcome};
use crate::host::decode;
use mu_common::secret::Secret;
use panel::{Action, Answer, Fetch, Panel, Probe, Saved, Want};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Whether an environment variable is set.
pub const ENV: u32 = 1;
/// The `/models` check.
pub const FETCH: u32 = 2;

/// The steps of calls no flow owns.
pub const ACCOUNT_STEPS: std::ops::Range<u32> = 50..60;
const OPEN: u32 = 50;
const GET: u32 = 51;
const SAVE: u32 = 52;

/// What the answer to `OPEN` or `GET` needs: the flow to make, and the endpoint to edit.
#[derive(Serialize, Deserialize)]
struct Start {
    flow: u64,
    id: String,
}

/// The panel in progress, and the composer text it displaced (put back when it ends).
pub struct Flow {
    /// Tells a late reply from this panel's.
    pub id: u64,
    panel: Panel,
    draft: String,
    /// A `/models` read or a host question is running; keys wait for its answer.
    checking: bool,
    ended: bool,
}

/// Asks the host which ids a new endpoint may not take; the answer starts the flow.
pub(super) fn open(flow: u64) -> Vec<Effect> {
    start(flow, "", OPEN, CUSTOM_OPEN, Args::of(&()))
}

/// Asks the host for the endpoint `id`; the answer starts the flow.
pub(super) fn edit(flow: u64, id: &str) -> Vec<Effect> {
    start(flow, id, GET, CUSTOM_GET, Args::of(&id))
}

fn start(flow: u64, id: &str, step: u32, name: &'static str, args: Args) -> Vec<Effect> {
    let note = serde_json::to_string(&Start { flow, id: id.to_string() }).unwrap_or_default();
    vec![Effect::HostCall { tag: Tag::unowned(step).noted(&note), name, args }]
}

/// The host's answer to `open` or `edit`: the flow to begin, or what to say instead.
pub(super) fn opened(step: u32, note: &str, r: Result<Value, String>) -> Result<Flow, Vec<Effect>> {
    let Ok(Start { flow, id }) = serde_json::from_str(note) else { return Err(Vec::new()) };
    let panel = match step {
        OPEN => {
            let Open { names, keys, dests } = decode(r).map_err(|e| vec![Effect::Error(e)])?;
            Panel::new(dests, names.into_iter().chain(keys).collect())
        }
        GET => match decode::<Edit>(r).map_err(|e| vec![Effect::Error(e)])? {
            Edit { def: Some(def), status, dests } => Panel::edited(dests, &id, &def, status),
            Edit { def: None, dests, .. } => {
                return Err(vec![Effect::Error(format!(
                    "no custom endpoint `{id}` in {}; `+ Add a custom endpoint…` starts a new one",
                    dests.providers
                ))]);
            }
        },
        _ => return Err(Vec::new()),
    };
    Ok(Flow { id: flow, panel, draft: String::new(), checking: false, ended: false })
}

impl Flow {
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Whether the composer is locked to the panel: it takes the key, or a check runs.
    pub fn typing(&self) -> bool {
        self.panel.awaits_key() || self.checking
    }

    /// Whether a check is running; nothing typed or pasted goes anywhere until it answers.
    pub fn busy(&self) -> bool {
        self.checking
    }

    /// Whether the masked composer is being asked for the key.
    pub fn awaits_key(&self) -> bool {
        self.panel.awaits_key()
    }

    /// What the panel leaves behind when it ends, however it ends.
    pub(super) fn left(mut self) -> Vec<Effect> {
        self.leave()
    }

    fn leave(&mut self) -> Vec<Effect> {
        self.ended = true;
        vec![Effect::Screen(Screen::Close), Effect::Unlock, Effect::RestoreDraft(std::mem::take(&mut self.draft))]
    }

    /// The composer's text, taken aside for the length of the panel; the composer is locked to it.
    pub(super) fn draft(&mut self, text: String) -> Vec<Effect> {
        self.draft = text;
        let mut fx = vec![Effect::Lock];
        fx.extend(self.show());
        fx
    }

    /// The panel's current step.
    fn show(&mut self) -> Vec<Effect> {
        if let Some(name) = self.panel.env_wanted() {
            return self.ask_env(name);
        }
        let mut fx = Vec::new();
        let notes = self.panel.take_notes();
        if !notes.is_empty() {
            fx.push(Effect::Notice(notes.join("\n")));
        }
        // The previous step's screen is replaced or dropped, never left on display.
        fx.push(Effect::Screen(Screen::Close));
        let view = self.panel.view();
        match view.want {
            Want::Key => fx.push(Effect::AskKey),
            Want::Pick | Want::Text { .. } => fx.push(Effect::Screen(Screen::Custom(Box::new(view)))),
        }
        fx
    }

    /// Asks the host whether the variable the auth screen names is set, then shows the screen.
    fn ask_env(&mut self, name: String) -> Vec<Effect> {
        self.checking = true;
        vec![Effect::HostCall { tag: Tag::owned(self.id, ENV).noted(&name), name: CUSTOM_ENV, args: Args::of(&name) }]
    }

    /// Feeds one answer to the panel and carries out what it asks for.
    pub(super) fn answer(&mut self, a: Answer) -> Vec<Effect> {
        match self.panel.answer(a) {
            Action::Pending => self.show(),
            Action::Close => self.cancel(),
            Action::Refused(m) => {
                // The panel keeps the field open on what was typed.
                let mut fx = self.show();
                fx.push(Effect::Error(m));
                fx
            }
            Action::Fetch(probe) => {
                let mut fx = self.show();
                fx.extend(self.check(probe));
                fx
            }
            Action::Save(saved) => self.save(*saved),
        }
    }

    /// The key the panel asked for: Enter in the masked composer.
    pub(super) fn key_typed(&mut self, key: &Secret) -> Vec<Effect> {
        match self.panel.key_typed(key) {
            Ok(()) => {
                let mut fx = vec![Effect::Unmask];
                fx.extend(self.show());
                fx
            }
            // The key stays in the composer, so it can be corrected.
            Err(e) => vec![Effect::Error(e)],
        }
    }

    /// Esc while the key is typed: back to the choice of how the endpoint takes one.
    pub(super) fn key_cancelled(&mut self) -> Vec<Effect> {
        let mut fx = vec![Effect::Unmask];
        fx.extend(self.answer(Answer::Back));
        fx
    }

    /// Esc: nothing is written.
    pub(super) fn cancel(&mut self) -> Vec<Effect> {
        let mut fx = self.leave();
        fx.push(Effect::Notice("cancelled; nothing was saved".into()));
        fx
    }

    /// Starts the check: the endpoint's `/models` is read with the draft's credential.
    fn check(&mut self, probe: Probe) -> Vec<Effect> {
        self.checking = true;
        vec![
            Effect::Notice(format!("checking {}/models…", probe.base_url)),
            Effect::HostCall { tag: Tag::owned(self.id, FETCH), name: CUSTOM_FETCH, args: Args::of(&probe) },
        ]
    }

    /// Only Save reaches here. The definition and key are written, then the listing is cached; the
    /// answer outlives the panel.
    fn save(&mut self, saved: Saved) -> Vec<Effect> {
        let note = if saved.editing { EDITED } else { ADDED };
        let mut fx = self.leave();
        fx.push(Effect::HostCall { tag: Tag::unowned(SAVE).noted(note), name: CUSTOM_SAVE, args: Args::of(&saved) });
        fx
    }

    /// A host question or the `/models` check answered. Only the panel that asked hears the answer.
    pub(super) fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow != self.id {
            return Vec::new();
        }
        match tag.step {
            ENV => {
                self.checking = false;
                self.panel.env_known(&tag.note, decode::<bool>(r).unwrap_or(false));
                self.show()
            }
            FETCH => {
                self.checking = false;
                match self.panel.fetched(decode::<Fetch>(r).unwrap_or_else(Fetch::Failed)) {
                    Action::Fetch(probe) => self.check(probe),
                    _ => self.show(),
                }
            }
            _ => Vec::new(),
        }
    }
}

const EDITED: &str = "edited";
const ADDED: &str = "added";

/// What a Save left behind.
fn saved_reply(note: &str, r: Result<Value, String>) -> Vec<Effect> {
    let written = || vec![Effect::RefreshCommands, Effect::RefreshModel];
    match decode::<Outcome>(r) {
        Ok(Outcome::Saved) => {
            let mut fx = vec![Effect::Notice(
                if note == EDITED {
                    "Endpoint updated; use /switch to try it or /model to save a role."
                } else {
                    "Provider configured; use /switch to try it or /model to save a role."
                }
                .into(),
            )];
            fx.extend(written());
            fx
        }
        Ok(Outcome::Failed { message, written: w }) => {
            // A definition saved without its key still counts as configured.
            let mut fx = vec![Effect::Error(message)];
            if w {
                fx.extend(written());
            }
            fx
        }
        Err(e) => vec![Effect::Error(e)],
    }
}

/// The answer to a call no flow owns.
pub(super) fn account_reply(step: u32, note: &str, r: Result<Value, String>) -> Vec<Effect> {
    match step {
        SAVE => saved_reply(note, r),
        _ => Vec::new(),
    }
}

/// Whether `step` is the answer that starts a flow.
pub(super) fn starts(step: u32) -> bool {
    step == OPEN || step == GET
}

/// The panel an `OPEN` or `GET` answer was asked for, which its tag's note names: the answer is taken only
/// while that panel is the latest one requested.
pub fn start_flow(step: u32, note: &str) -> Option<u64> {
    if !starts(step) {
        return None;
    }
    serde_json::from_str::<Start>(note).ok().map(|s| s.flow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::FlowSlot;
    use crate::host::custom::Destinations;
    use crate::host::encode;
    use panel::View;
    use serde_json::json;

    fn open() -> Open {
        Open {
            names: Vec::new(),
            keys: Vec::new(),
            dests: Destinations { providers: "/p/providers.toml".into(), auth: "/p/auth.json".into() },
        }
    }

    /// The call among `fx` named `name`.
    fn call(fx: &[Effect], name: &str) -> (Tag, Value) {
        fx.iter()
            .find_map(|e| match e {
                Effect::HostCall { tag, name: n, args } if *n == name => Some((tag.clone(), args.0.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    /// The screen the effects show.
    fn view(fx: &[Effect]) -> &View {
        fx.iter()
            .find_map(|e| match e {
                Effect::Screen(Screen::Custom(v)) => Some(&**v),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no screen in {fx:?}"))
    }

    /// A panel at its first screen, with `draft` taken aside; returns the slot and that screen's effects.
    fn started(id: u64, draft: &str) -> (FlowSlot, Vec<Effect>) {
        let mut slot = FlowSlot::Idle;
        let fx = slot.start_custom(id);
        let (tag, _) = call(&fx, CUSTOM_OPEN);
        assert_eq!(slot.reply(tag, Ok(encode(&open()))), [Effect::TakeDraft]);
        let fx = slot.custom_draft(draft.into());
        (slot, fx)
    }

    fn pick(slot: &mut FlowSlot, fx: &[Effect], label: &str) -> Vec<Effect> {
        let i = view(fx).rows.iter().position(|r| r.label.starts_with(label)).expect(label);
        let fx = slot.custom_answer(Answer::Pick(i));
        // The auth screen asks whether its variable is set before it shows.
        match fx.iter().any(|e| matches!(e, Effect::HostCall { name: CUSTOM_ENV, .. })) {
            true => slot.reply(call(&fx, CUSTOM_ENV).0, Ok(json!(false))),
            false => fx,
        }
    }

    #[test]
    fn the_panel_locks_the_composer_and_shows_its_first_screen() {
        let (slot, fx) = started(7, "my draft");
        assert_eq!(fx[0], Effect::Lock);
        assert_eq!(fx[1], Effect::Screen(Screen::Close));
        assert_eq!(view(&fx).title, "Add a custom endpoint");
        assert!(slot.custom().is_some_and(|f| f.id == 7 && !f.typing()));
    }

    #[test]
    fn an_unknown_endpoint_is_an_error_and_starts_nothing() {
        let mut slot = FlowSlot::Idle;
        let fx = slot.start_custom_edit(2, "nope");
        let (tag, args) = call(&fx, CUSTOM_GET);
        assert_eq!(args, json!("nope"));
        let edit = Edit { def: None, status: crate::host::endpoint::KeyStatus::None, dests: open().dests };
        let fx = slot.reply(tag, Ok(encode(&edit)));
        assert!(matches!(fx.as_slice(), [Effect::Error(m)] if m.contains("no custom endpoint `nope`")), "{fx:?}");
        assert!(slot.custom().is_none());
    }

    #[test]
    fn leaving_the_panel_gives_the_draft_back_and_writes_nothing() {
        let (mut slot, _) = started(1, "my draft");
        let fx = slot.custom_answer(Answer::Back);
        assert_eq!(
            fx,
            [
                Effect::Screen(Screen::Close),
                Effect::Unlock,
                Effect::RestoreDraft("my draft".into()),
                Effect::Notice("cancelled; nothing was saved".into())
            ]
        );
        assert!(slot.custom().is_none());
    }

    #[test]
    fn a_save_ends_the_flow_and_its_answer_outlives_it() {
        let (mut slot, fx) = started(4, "draft");
        let fx = pick(&mut slot, &fx, "Provider id");
        assert!(matches!(view(&fx).want, Want::Text { .. }));
        let fx = slot.custom_answer(Answer::Text("modal".into()));
        let fx = pick(&mut slot, &fx, "Base URL");
        assert!(matches!(view(&fx).want, Want::Text { .. }));
        let fx = slot.custom_answer(Answer::Text("https://modal.example/v1".into()));
        let fx = pick(&mut slot, &fx, "Key");
        let fx = pick(&mut slot, &fx, "No authentication");
        let fx = pick(&mut slot, &fx, "Save");
        let (tag, args) = call(&fx, CUSTOM_SAVE);
        assert_eq!(tag.flow, 0, "the answer outlives the flow");
        assert_eq!(args["id"], "modal");
        assert!(fx.contains(&Effect::RestoreDraft("draft".into())));
        assert!(slot.custom().is_none());
        assert_eq!(
            slot.reply(tag.clone(), Ok(encode(&Outcome::Saved))),
            [
                Effect::Notice("Provider configured; use /switch to try it or /model to save a role.".into()),
                Effect::RefreshCommands,
                Effect::RefreshModel
            ]
        );
        let failed = Outcome::Failed { message: "no".into(), written: false };
        assert_eq!(slot.reply(tag, Ok(encode(&failed))), [Effect::Error("no".into())]);
    }

    #[test]
    fn the_models_check_answers_only_the_panel_that_asked() {
        let (mut slot, fx) = started(5, "");
        let fx = pick(&mut slot, &fx, "Provider id");
        assert!(matches!(view(&fx).want, Want::Text { .. }));
        let fx = slot.custom_answer(Answer::Text("modal".into()));
        let fx = pick(&mut slot, &fx, "Base URL");
        assert!(matches!(view(&fx).want, Want::Text { .. }));
        let fx = slot.custom_answer(Answer::Text("https://modal.example/v1".into()));
        let fx = pick(&mut slot, &fx, "Key");
        let fx = pick(&mut slot, &fx, "No authentication");
        let fx = pick(&mut slot, &fx, "Models");
        let (tag, args) = call(&fx, CUSTOM_FETCH);
        assert_eq!((tag.flow, tag.step), (5, FETCH));
        assert_eq!(args["base_url"], "https://modal.example/v1");
        assert!(slot.custom().is_some_and(Flow::busy), "keys wait for the answer");
        let answer = Ok(encode(&Fetch::Listed(Vec::new())));
        assert!(slot.reply(Tag::owned(9, FETCH), answer.clone()).is_empty(), "another panel's answer");
        assert!(slot.custom().is_some_and(Flow::busy));
        let fx = slot.reply(tag, answer);
        assert!(matches!(view(&fx).want, Want::Pick));
        assert!(slot.custom().is_some_and(|f| !f.busy()));
    }
}
