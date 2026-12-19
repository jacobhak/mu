//! A document review: the plan or report on screen, the actions under it and the keys that move
//! between them. The document's rows and their wrapping are the UI's: it reports how many it has.

use std::path::PathBuf;

use crate::host::models::Tier;
use crate::keymap::{self as k, Keymap};
use crate::keys::{Key, KeyCode, Mods};
use crate::select::{Hint, clean_paste};
use crate::units::format_number;
use mu_base::events::{ActionChoice, ActionInput, ReviewRequest};

pub enum ReviewResult {
    Pending,
    Cancelled,
    Copy,
    Edit,
    Decided(ActionChoice),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Focus {
    Body,
    Actions,
}

pub struct Row {
    pub id: String,
    pub label: String,
    pub off: bool,
    pub input: ActionInput,
    pub approves: bool,
}

pub struct Review {
    pub file: Option<PathBuf>,
    pub cancel_turn: bool,
    pub cancel_notice: String,
    pub header: String,
    pub title: String,
    pub uri: Option<String>,
    pub content: String,
    /// Rows the UI shows the document in, and how many of them fit; the UI sets both as it draws.
    pub body_len: usize,
    pub body_h: usize,
    pub scroll: usize,
    pub focus: Focus,
    pub actions: Vec<Row>,
    pub note: Option<String>,
    pub sel: usize,
    pub models: bool,
    pub tiers: Vec<Tier>,
    pub tier: usize,
    pub editing: bool,
    pub text: String,
}

impl Review {
    pub fn new(req: ReviewRequest, context: Option<(u64, u64)>, tiers: Vec<Tier>) -> Self {
        let tier = tiers.iter().position(|t| t.role == "default").unwrap_or(0);
        let actions: Vec<Row> = req
            .actions
            .into_iter()
            .map(|a| {
                let (label, off) = match context.filter(|_| a.keeps_context) {
                    Some((t, w)) => {
                        (format!("{} (~{} / {})", a.label, format_number(t), format_number(w)), t * 100 > 95 * w)
                    }
                    None => (a.label, false),
                };
                Row { id: a.id, label, off: off || a.disabled, input: a.input, approves: a.approves }
            })
            .collect();
        let sel = if actions.get(req.default).is_some_and(|r| !r.off) {
            req.default
        } else {
            actions.iter().position(|r| !r.off).unwrap_or(0)
        };
        Self {
            file: req.file,
            cancel_turn: req.cancel_turn,
            cancel_notice: req.cancel_notice,
            header: req.header,
            title: req.title,
            uri: req.uri,
            content: req.content,
            body_len: 0,
            body_h: 10,
            scroll: 0,
            focus: Focus::Actions,
            actions,
            note: req.note,
            sel,
            models: req.models,
            tiers,
            tier,
            editing: false,
            text: String::new(),
        }
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn on_paste(&mut self, s: &str) {
        if self.editing {
            self.text.push_str(&clean_paste(s));
        }
    }

    pub fn slider(&self) -> bool {
        self.models && self.tiers.len() > 1
    }

    fn model(&self) -> Option<String> {
        if self.slider() { self.tiers[self.tier].model.clone() } else { None }
    }

    fn choice(&self, text: Option<String>) -> ReviewResult {
        let row = &self.actions[self.sel];
        let model = if row.approves { self.model() } else { None };
        ReviewResult::Decided(ActionChoice { id: row.id.clone(), text, model })
    }

    pub fn selected_input(&self) -> Option<ActionInput> {
        self.actions.get(self.sel).map(|r| r.input)
    }

    fn max_scroll(&self) -> usize {
        self.body_len.saturating_sub(self.body_h)
    }

    fn scroll_by(&mut self, d: isize) {
        self.scroll = self.scroll.saturating_add_signed(d).min(self.max_scroll());
    }

    fn enabled(&self, i: usize) -> bool {
        !self.actions[i].off
    }

    pub fn on_key(&mut self, key: Key, km: &Keymap) -> ReviewResult {
        let k = &key;
        let plain = !k.mods.intersects(Mods::CTRL | Mods::ALT);
        if self.editing {
            if km.hit(&k::REVIEW_FEEDBACK_BACK, k) {
                self.editing = false;
                self.text.clear();
            } else if km.hit(&k::SUBMIT, k) && self.selected_input() == Some(ActionInput::Optional) {
                let text = self.text.trim();
                let text = (!text.is_empty()).then(|| self.text.clone());
                return self.choice(text);
            } else if km.hit(&k::SUBMIT, k) && !self.text.trim().is_empty() {
                return self.choice(Some(self.text.clone()));
            } else if km.hit(&k::BACKSPACE, k) {
                self.text.pop();
            } else if km.hit(&k::DELETE_WORD_BACK, k) {
                let trimmed = self.text.trim_end();
                let keep = trimmed.rfind(char::is_whitespace).map_or(0, |i| i + 1);
                self.text.truncate(keep);
            } else if km.hit(&k::REVIEW_CANCEL, k) {
                return ReviewResult::Cancelled;
            } else if km.hit(&k::KILL_BOL, k) {
                self.text.clear();
            } else if let KeyCode::Char(c) = k.code
                && plain
            {
                self.text.push(c);
            }
            return ReviewResult::Pending;
        }
        let page = self.body_h.saturating_sub(1).max(1) as isize;
        if km.hit(&k::REVIEW_CANCEL, k) {
            return ReviewResult::Cancelled;
        } else if km.hit(&k::REVIEW_EDIT, k) && self.file.is_some() {
            return ReviewResult::Edit;
        } else if km.hit(&k::REVIEW_COPY, k) {
            return ReviewResult::Copy;
        } else if km.hit(&k::REVIEW_NOTE, k)
            && self.focus == Focus::Actions
            && self.selected_input() == Some(ActionInput::Optional)
        {
            self.editing = true;
        } else if km.hit(&k::REVIEW_TOGGLE_FOCUS, k) {
            self.focus = if self.focus == Focus::Body { Focus::Actions } else { Focus::Body };
        } else if km.hit(&k::REVIEW_PAGE_UP, k) {
            self.scroll_by(-page);
        } else if km.hit(&k::REVIEW_PAGE_DOWN, k) {
            self.scroll_by(page);
        } else if km.hit(&k::REVIEW_TOP, k) {
            self.scroll = 0;
        } else if km.hit(&k::REVIEW_BOTTOM, k) {
            self.scroll = self.max_scroll();
        } else if self.focus == Focus::Body {
            if km.hit(&k::REVIEW_SCROLL_UP, k) {
                self.scroll_by(-1);
            } else if km.hit(&k::REVIEW_SCROLL_DOWN, k) {
                if self.scroll >= self.max_scroll() {
                    self.focus = Focus::Actions;
                } else {
                    self.scroll_by(1);
                }
            } else if km.hit(&k::REVIEW_DOC_TOP, k) {
                self.scroll = 0;
            } else if km.hit(&k::REVIEW_DOC_BOTTOM, k) {
                self.scroll = self.max_scroll();
            } else if km.hit(&k::REVIEW_TO_ACTIONS, k) {
                self.focus = Focus::Actions;
            }
        } else if km.hit(&k::REVIEW_SELECT_PREV, k) {
            match (0..self.sel).rev().find(|&i| self.enabled(i)) {
                Some(i) => self.sel = i,
                None => self.focus = Focus::Body,
            }
        } else if km.hit(&k::REVIEW_SELECT_NEXT, k) {
            if let Some(i) = (self.sel + 1..self.actions.len()).find(|&i| self.enabled(i)) {
                self.sel = i;
            }
        } else if km.hit(&k::REVIEW_TIER_PREV, k) || (km.hit(&k::REVIEW_SLIDER_PREV, k) && self.slider()) {
            self.tier = self.tier.saturating_sub(1);
        } else if km.hit(&k::REVIEW_TIER_NEXT, k) {
            self.tier = (self.tier + 1).min(self.tiers.len().saturating_sub(1));
        } else if km.hit(&k::REVIEW_SLIDER_NEXT, k) && self.slider() {
            self.tier = (self.tier + 1).min(self.tiers.len() - 1);
        } else if km.hit(&k::REVIEW_CONFIRM, k) {
            let Some(row) = self.actions.get(self.sel) else { return ReviewResult::Pending };
            if row.off {
                return ReviewResult::Pending;
            }
            if row.input == ActionInput::Required {
                self.editing = true;
                return ReviewResult::Pending;
            }
            return self.choice(None);
        } else if k.mods == Mods::NONE
            && let KeyCode::Char(c @ '1'..='9') = k.code
        {
            let i = (c as u8 - b'1') as usize;
            if let Some(row) = self.actions.get(i)
                && !row.off
            {
                self.sel = i;
                self.focus = Focus::Actions;
                if row.input == ActionInput::Required {
                    self.editing = true;
                    return ReviewResult::Pending;
                }
                return self.choice(None);
            }
        }
        ReviewResult::Pending
    }

    /// The key line under the actions: what the keys do on the screen as it is now.
    pub fn help(&self) -> Hint {
        let cancel = |h: Hint| h.then_action(&k::REVIEW_CANCEL, "cancel");
        if self.editing {
            return Hint::default().then_action(&k::SUBMIT, "send").then_action(&k::REVIEW_FEEDBACK_BACK, "back");
        }
        if self.focus == Focus::Body {
            let mut h = Hint::of(&[("↑↓", "scroll"), ("PgUp/PgDn", "page"), ("g/G", "ends")])
                .then_action(&k::REVIEW_COPY, "copy");
            if self.file.is_some() {
                h = h.then_action(&k::REVIEW_EDIT, "edit");
            }
            return cancel(h.then_action(&k::REVIEW_TOGGLE_FOCUS, "actions"));
        }
        let mut h = Hint::of(&[("↑↓", "select")]).then_action(&k::REVIEW_CONFIRM, "confirm");
        if self.slider() {
            h = h.then("←→", "model");
        }
        h = h.then_action(&k::REVIEW_COPY, "copy");
        if self.file.is_some() {
            h = h.then_action(&k::REVIEW_EDIT, "edit");
        }
        h = h.then_action(&k::REVIEW_TOGGLE_FOCUS, "document");
        if self.selected_input() == Some(ActionInput::Optional) {
            h = h.then_action(&k::REVIEW_NOTE, "note");
        }
        cancel(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::ActionSpec;

    fn key(code: KeyCode) -> Key {
        Key::plain(code)
    }

    fn spec(id: &str, label: &str, input: ActionInput, keeps: bool, approves: bool) -> ActionSpec {
        ActionSpec { id: id.into(), label: label.into(), disabled: false, input, keeps_context: keeps, approves }
    }

    fn request(stored: bool) -> ReviewRequest {
        let n = ActionInput::None;
        ReviewRequest {
            header: "Plan review".into(),
            title: "T".into(),
            uri: Some("local://t-plan.md".into()),
            file: Some(PathBuf::new()),
            content: "x".into(),
            note: None,
            actions: vec![
                spec("execute", "Approve and execute", n, false, true),
                spec("compact", "Approve and compact context", n, false, true),
                spec("keep", "Approve and keep context", n, true, true),
                if stored {
                    spec("drop", "Drop plan", n, false, false)
                } else {
                    spec("park", "Park plan", n, false, false)
                },
                spec("refine", "Refine plan", ActionInput::Required, false, false),
            ],
            default: 0,
            models: true,
            cancel_turn: !stored,
            cancel_notice: String::new(),
        }
    }

    fn tiers() -> Vec<Tier> {
        ["smol", "default"]
            .iter()
            .map(|r| Tier { role: r.to_string(), detail: "d".into(), model: Some(format!("@{r}")) })
            .collect()
    }

    fn decided(r: ReviewResult) -> ActionChoice {
        match r {
            ReviewResult::Decided(c) => c,
            _ => panic!("not decided"),
        }
    }

    #[test]
    fn keep_label_and_disable() {
        let km = Keymap::defaults();
        let r = Review::new(request(false), Some((42_000, 200_000)), vec![]);
        assert_eq!(r.actions[2].label, "Approve and keep context (~42K / 200K)");
        assert!(!r.actions[2].off);
        let mut r = Review::new(request(false), Some((196_000, 200_000)), vec![]);
        assert!(r.actions[2].off);
        r.sel = 1;
        r.on_key(key(KeyCode::Down), &km);
        assert_eq!(r.sel, 3);
    }

    #[test]
    fn refine_takes_text_and_esc_leaves_it() {
        let km = Keymap::defaults();
        let mut r = Review::new(request(false), None, vec![]);
        r.sel = 4;
        r.on_key(key(KeyCode::Enter), &km);
        assert!(r.editing);
        r.on_key(key(KeyCode::Char('a')), &km);
        assert!(matches!(r.on_key(key(KeyCode::Esc), &km), ReviewResult::Pending));
        assert!(!r.editing);
        r.on_key(key(KeyCode::Enter), &km);
        assert!(matches!(r.on_key(key(KeyCode::Enter), &km), ReviewResult::Pending), "feedback is required");
        r.on_key(key(KeyCode::Char('x')), &km);
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.text.as_deref()), ("refine", Some("x")));
    }

    #[test]
    fn n_adds_a_note_on_an_optional_row() {
        let km = Keymap::defaults();
        let mut req = request(false);
        req.actions[0].input = ActionInput::Optional;
        let mut r = Review::new(req, None, vec![]);
        r.on_key(key(KeyCode::Char('n')), &km);
        assert!(r.editing);
        r.on_key(key(KeyCode::Char('h')), &km);
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.text.as_deref()), ("execute", Some("h")));
        let mut req = request(false);
        req.actions[0].input = ActionInput::Optional;
        let mut r = Review::new(req, None, vec![]);
        r.on_key(key(KeyCode::Char('n')), &km);
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).text, None, "the note is optional");
    }

    #[test]
    fn the_model_tier_goes_with_an_approving_action_only() {
        let km = Keymap::defaults();
        let mut r = Review::new(request(false), None, tiers());
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.model.as_deref()), ("execute", Some("@default")));
        let mut r = Review::new(request(false), None, tiers());
        r.on_key(key(KeyCode::Left), &km);
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).model.as_deref(), Some("@smol"));
        let mut r = Review::new(request(false), None, tiers().into_iter().take(1).collect());
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).model, None, "one tier offers no choice");
        let mut r = Review::new(request(false), None, tiers());
        for _ in 0..3 {
            r.on_key(key(KeyCode::Down), &km);
        }
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.model), ("park", None));
    }
}
