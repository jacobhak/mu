//! `/web` setup in the slot: the wizard's steps become effects, the save is a host call whose reply
//! comes back tagged with the flow's id and step. It starts from `/web`, or from a `web_search` call
//! that found no backend; that call waits on `WebSetupDone`.

pub mod wizard;

use self::wizard::{Answer, Step, Wizard};
use super::{Effect, Screen, Tag};
use crate::host::web::{SET_WEB, WebState};
use mu_base::web_search::{SearchBackend, WebSearch, label};
use serde_json::Value;

enum Phase {
    Asking,
    /// The choice is on its way to the host.
    Saving(WebSearch),
    Ended,
}

pub struct Flow {
    id: u64,
    /// Bumped with each host call; a reply for another step is not this flow's.
    step: u32,
    wizard: Wizard,
    phase: Phase,
}

impl Flow {
    pub fn new(id: u64, state: WebState) -> Self {
        let WebState { current, keys } = state;
        let wizard = Wizard::new(current, move |id| keys.iter().any(|k| k == id));
        Self { id, step: 0, wizard, phase: Phase::Asking }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn ended(&self) -> bool {
        matches!(self.phase, Phase::Ended)
    }

    /// What the flow leaves when another displaces it: the waiting call is told no.
    pub fn left(self) -> Vec<Effect> {
        vec![Effect::WebSetupDone(false)]
    }

    /// The effects of the wizard's current step.
    pub fn show(&mut self) -> Vec<Effect> {
        match self.wizard.step() {
            Step::Pick { title, context, items } => vec![Effect::Screen(Screen::WebPick { title, context, items })],
            Step::NeedKey(id) => vec![Effect::AddKey(id.to_string())],
            Step::Done(w) => {
                self.step += 1;
                let args = serde_json::to_value(&w).unwrap_or_default();
                self.phase = Phase::Saving(w);
                vec![Effect::HostCall { tag: Tag { flow: self.id, step: self.step }, name: SET_WEB, args }]
            }
            Step::Cancelled => {
                self.phase = Phase::Ended;
                vec![Effect::Notice("web search was not set up".into()), Effect::WebSetupDone(false)]
            }
        }
    }

    /// The row chosen on the step's picker, or `None` when it was dismissed.
    pub fn pick(&mut self, row: Option<usize>) -> Vec<Effect> {
        self.answer(row.map_or(Answer::Cancel, Answer::Pick))
    }

    /// The key flow the wizard asked for ended.
    pub fn key_done(&mut self, saved: bool) -> Vec<Effect> {
        self.answer(if saved { Answer::KeySaved } else { Answer::KeyCancelled })
    }

    fn answer(&mut self, a: Answer) -> Vec<Effect> {
        if !matches!(self.phase, Phase::Asking) {
            return Vec::new();
        }
        self.wizard.answer(a);
        self.show()
    }

    /// The host's answer to the save. Another step's or flow's reply is dropped.
    pub fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag != (Tag { flow: self.id, step: self.step }) {
            return Vec::new();
        }
        let Phase::Saving(w) = std::mem::replace(&mut self.phase, Phase::Ended) else {
            return Vec::new();
        };
        match r {
            Ok(_) => {
                let notice = if w.backend == SearchBackend::Off {
                    "web search is off".to_string()
                } else {
                    format!("web search: {}", label(w.backend, w.keyless))
                };
                vec![Effect::Notice(notice), Effect::WebSetupDone(w.backend != SearchBackend::Off)]
            }
            Err(e) => {
                vec![Effect::Error(format!("could not save the web search choice: {e}")), Effect::WebSetupDone(false)]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flow() -> Flow {
        Flow::new(7, WebState { current: None, keys: vec!["exa".into()] })
    }

    fn saving(fx: &[Effect]) -> Tag {
        match fx {
            [Effect::HostCall { tag, name, .. }] if *name == SET_WEB => *tag,
            other => panic!("no save: {other:?}"),
        }
    }

    #[test]
    fn it_opens_on_the_backend_picker() {
        let fx = flow().show();
        let [Effect::Screen(Screen::WebPick { title, items, .. })] = fx.as_slice() else { panic!("{fx:?}") };
        assert_eq!(title, "Web search: choose where searches go");
        assert_eq!(items.len(), 7);
    }

    #[test]
    fn choosing_off_saves_and_tells_the_waiting_call_no() {
        let mut f = flow();
        f.show();
        let tag = saving(&f.pick(Some(6)));
        assert!(!f.ended(), "the flow waits for the host's answer");
        let fx = f.reply(tag, Ok(json!(null)));
        assert_eq!(fx, [Effect::Notice("web search is off".into()), Effect::WebSetupDone(false)]);
        assert!(f.ended());
    }

    #[test]
    fn a_stored_key_saves_a_backend_that_is_ready() {
        let mut f = flow();
        f.show();
        let tag = saving(&f.pick(Some(3)));
        let fx = f.reply(tag, Ok(json!(null)));
        assert_eq!(fx, [Effect::Notice("web search: Exa (API key)".into()), Effect::WebSetupDone(true)]);
    }

    #[test]
    fn a_failed_save_is_an_error_and_not_ready() {
        let mut f = flow();
        f.show();
        let tag = saving(&f.pick(Some(6)));
        let fx = f.reply(tag, Err("disk full".into()));
        assert_eq!(
            fx,
            [Effect::Error("could not save the web search choice: disk full".into()), Effect::WebSetupDone(false)]
        );
    }

    #[test]
    fn a_reply_for_another_flow_or_step_is_dropped() {
        let mut f = flow();
        f.show();
        let tag = saving(&f.pick(Some(6)));
        assert!(f.reply(Tag { flow: 8, ..tag }, Ok(json!(null))).is_empty());
        assert!(f.reply(Tag { step: tag.step + 1, ..tag }, Ok(json!(null))).is_empty());
        assert!(!f.ended());
        assert!(f.pick(Some(0)).is_empty(), "answers wait while the save runs");
        assert!(!f.reply(tag, Ok(json!(null))).is_empty());
    }

    #[test]
    fn dismissing_the_picker_says_so_and_releases_the_call() {
        let mut f = flow();
        f.show();
        let fx = f.pick(None);
        assert_eq!(fx, [Effect::Notice("web search was not set up".into()), Effect::WebSetupDone(false)]);
        assert!(f.ended());
    }

    #[test]
    fn a_keyed_backend_without_a_key_asks_for_it_and_resumes() {
        let mut f = flow();
        f.show();
        assert_eq!(f.pick(Some(4)), [Effect::AddKey("anthropic".into())]);
        let fx = f.key_done(false);
        assert!(matches!(fx.as_slice(), [Effect::Screen(Screen::WebPick { .. })]));
        f.pick(Some(4));
        saving(&f.key_done(true));
    }
}
