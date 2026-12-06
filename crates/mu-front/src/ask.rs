//! An ask in progress: its questions, the answer to each so far, and the picker on screen.

use tokio::sync::oneshot;

use crate::dialogs::Said;
use crate::keymap::{self, Keymap};
use crate::keys::Key;
use crate::select::{Hint, HintKey, Item, Select, SelectResult};
use mu_base::events::{Answer, AskQuestion};

/// The question as a picker: its options, a free-text row, multi-select, the recommended choice
/// preselected. Single-select answers on the digit keys (`y`/`n` for a confirm), and a note can be
/// typed on the highlighted option (Tab, or Right). Options show their
/// descriptions in place.
pub fn ask_select(q: &AskQuestion) -> Select {
    ask_at(q, None, None)
}

/// A question's picker: `pos` is its place among the questions (`k` of `n`) for the title, and
/// `prior` its earlier answer, preselected so a revisit shows it.
fn ask_at(q: &AskQuestion, pos: Option<(usize, usize)>, prior: Option<&Answer>) -> Select {
    let items: Vec<Item> = q
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| Item {
            label: if q.recommended == Some(i) { format!("{} (Recommended)", o.label) } else { o.label.clone() },
            detail: o.description.clone().unwrap_or_default(),
        })
        .collect();
    let previews = q.options.iter().map(|o| o.preview.clone()).collect();
    let kinds = q.options.iter().map(|o| o.kind).collect();
    let title = q.header.as_ref().map_or(q.question.clone(), |h| format!("{h}: {}", q.question));
    let title = match pos {
        Some((k, n)) => format!("{k}/{n} · {title}"),
        None => title,
    };
    let back = pos.is_some_and(|(k, _)| k > 1);
    let mut s = Select::new(&title, items)
        .context(q.context.as_deref().unwrap_or(""))
        .free_text("Other (type your own)")
        .previews(previews)
        .preview_kinds(kinds)
        .notes()
        .unfiltered()
        .described()
        .back_keys(back)
        .hint(ask_hint(q, pos));
    if q.skippable {
        s = s.skip_row("Skip");
    }
    if q.multi {
        s = s.multi();
    } else if q.confirm {
        s = s.quick_keys(vec![('y', 0), ('n', 1)]);
    } else {
        let n = q.options.len().min(9);
        s = s.quick_keys((0..n).map(|i| (char::from(b'1' + i as u8), i)).collect());
    }
    match prior {
        Some(prior) => prefill(s, q, prior),
        None => match q.recommended {
            Some(r) => s.preselect(r),
            None => s,
        },
    }
}

/// Preselects an earlier answer: its options, its note, or its free text.
fn prefill(s: Select, q: &AskQuestion, prior: &Answer) -> Select {
    let indices = |labels: &[String]| -> Vec<usize> {
        labels.iter().filter_map(|l| q.options.iter().position(|o| o.label == *l)).collect()
    };
    match prior {
        Answer::Options(labels) => s.preselect_all(&indices(labels)),
        Answer::Noted { picks, note } => s.preselect_all(&indices(picks)).note_text(note),
        Answer::Custom(text) => s.prefill_text(text),
        Answer::Skipped => s.prefill_skip(),
        Answer::Cancelled => s,
    }
}

/// The footer: the keys of the question's kind, then how to go back (or cancel, on the first).
fn ask_hint(q: &AskQuestion, pos: Option<(usize, usize)>) -> Hint {
    let mut hint = if q.multi {
        Hint::of(&[("↑↓", "move"), ("Space", "mark"), ("Tab/→", "note"), ("Enter", "submit")])
    } else if q.confirm {
        Hint::of(&[("y", "yes"), ("n", "no"), ("Enter", "choose"), ("Tab/→", "note")])
    } else {
        Hint::of(&[("↑↓", "move"), ("Enter", "choose")])
            .then(&format!("1–{}", q.options.len().min(9)), "pick")
            .then("Tab/→", "note")
    };
    if pos.is_some_and(|(k, _)| k > 1) {
        hint = hint.then("← / ⇧Tab", "back");
    }
    hint = hint.then_action(&keymap::SELECT_CANCEL, "cancel");
    if q.context.as_ref().is_some_and(|c| !c.trim().is_empty()) {
        hint.0.insert(0, (HintKey::Text("PgUp/PgDn".into()), "context".into()));
    }
    hint
}

/// The review screen: each question with its answer, then a Submit row, which starts highlighted.
fn review_select(qs: &[AskQuestion], answers: &[Option<Answer>]) -> Select {
    let mut items: Vec<Item> = qs
        .iter()
        .zip(answers)
        .enumerate()
        .map(|(i, (q, a))| {
            let name = q.header.as_deref().filter(|h| !h.is_empty()).map_or(q.question.as_str(), |h| h);
            Item {
                label: format!("{}. {}", i + 1, name.replace('\n', " ")),
                detail: a.as_ref().map_or(String::new(), answer_text),
            }
        })
        .collect();
    items.push(Item { label: "Submit answers".into(), detail: String::new() });
    let submit = qs.len();
    Select::new("Review your answers", items).preselect(submit).back_keys(true).hint(
        Hint::of(&[("↑↓", "move"), ("Enter", "reopen or submit"), ("← / ⇧Tab", "back")])
            .then_action(&keymap::SELECT_CANCEL, "cancel"),
    )
}

/// An answer on one line, as the review lists it.
fn answer_text(a: &Answer) -> String {
    let text = match a {
        Answer::Options(picks) => picks.join(", "),
        Answer::Noted { picks, note } => format!("{} — note: {note}", picks.join(", ")),
        Answer::Custom(t) => format!("\"{t}\""),
        Answer::Skipped => "(skipped)".to_string(),
        Answer::Cancelled => "(cancelled)".to_string(),
    };
    text.replace('\n', " ")
}

pub struct AskState {
    qs: Vec<AskQuestion>,
    /// The question being answered, or reopened from the review.
    idx: usize,
    /// Each question's answer. Going back keeps them, so a revised answer replaces the earlier one.
    answers: Vec<Option<Answer>>,
    /// The picker for question `idx`, or the review list while `review` is set.
    sel: Select,
    review: bool,
    /// Reopened from the review: answering the question returns to the review.
    revisit: bool,
    reply: Option<oneshot::Sender<Option<Vec<Answer>>>>,
    said: Option<Said>,
}

impl AskState {
    pub fn new(qs: Vec<AskQuestion>, reply: oneshot::Sender<Option<Vec<Answer>>>) -> Self {
        let answers = vec![None; qs.len()];
        let sel = picker(&qs, 0, &answers);
        AskState { qs, idx: 0, answers, sel, review: false, revisit: false, reply: Some(reply), said: None }
    }

    pub fn select(&self) -> &Select {
        &self.sel
    }

    pub fn select_mut(&mut self) -> &mut Select {
        &mut self.sel
    }

    /// Whether the review list is on screen rather than a question.
    pub fn on_review(&self) -> bool {
        self.review
    }

    /// The question on screen (the last one while the review shows).
    pub fn question(&self) -> &AskQuestion {
        &self.qs[self.idx]
    }

    /// The turn it belonged to ended before it was answered.
    pub fn reply_closed(&self) -> bool {
        self.reply.as_ref().is_some_and(|r| r.is_closed())
    }

    /// Shows question `idx` with its earlier answer.
    fn goto(&mut self, idx: usize) {
        self.idx = idx;
        self.review = false;
        self.revisit = false;
        self.sel = picker(&self.qs, idx, &self.answers);
    }

    fn show_review(&mut self) {
        self.review = true;
        self.revisit = false;
        self.sel = review_select(&self.qs, &self.answers);
    }

    /// Replies with every answer; a question never answered reads as cancelled.
    fn done(mut self) -> Option<Self> {
        let all: Vec<Answer> = self.answers.drain(..).map(|a| a.unwrap_or(Answer::Cancelled)).collect();
        self.reply_with(all)
    }

    /// Cancels from the current question on: the answers before it stand; from the review, all cancel.
    fn cancel(mut self) -> Option<Self> {
        let cut = if self.review { 0 } else { self.idx };
        let all: Vec<Answer> = self
            .answers
            .drain(..)
            .enumerate()
            .map(|(i, a)| match a {
                Some(a) if i < cut => a,
                _ => Answer::Cancelled,
            })
            .collect();
        self.reply_with(all)
    }

    /// Replies, and keeps what it said for `key`. The ask is over once `reply` is gone.
    fn reply_with(mut self, all: Vec<Answer>) -> Option<Self> {
        if let Some(r) = self.reply.take() {
            let all = Some(all);
            self.said = Some(Said {
                approval: false,
                summary: self.qs.first().map(|q| q.question.clone()).unwrap_or_default(),
                answer: mu_base::events::answers_line(&all),
            });
            let _ = r.send(all);
        }
        Some(self)
    }

    /// Handles one key. The ask is `None` once it has replied, with what it answered.
    pub fn key(self, k: Key, km: &Keymap) -> (Option<Self>, Option<Said>) {
        match self.on_key(k, km) {
            Some(mut done) if done.reply.is_none() => (None, done.said.take()),
            open => (open, None),
        }
    }

    fn on_key(mut self, k: Key, km: &Keymap) -> Option<Self> {
        let n = self.qs.len();
        let res = self.sel.on_key(k, km);
        if matches!(res, SelectResult::Pending) {
            return Some(self);
        }
        if self.review {
            match res {
                SelectResult::Chosen(i) if i.first() == Some(&n) => return self.done(),
                SelectResult::Chosen(i) => {
                    if let Some(&j) = i.first() {
                        self.goto(j);
                        self.revisit = true;
                    }
                }
                SelectResult::Back => self.goto(n - 1),
                SelectResult::Cancelled => return self.cancel(),
                _ => {}
            }
            return Some(self);
        }
        let ans = match res {
            SelectResult::Chosen(i) => Answer::Options(picked_labels(&self.qs[self.idx], &i)),
            SelectResult::Noted(i, note) => Answer::Noted { picks: picked_labels(&self.qs[self.idx], &i), note },
            SelectResult::Text(t) => Answer::Custom(t),
            SelectResult::Skipped => Answer::Skipped,
            SelectResult::Back => {
                if self.idx > 0 {
                    self.goto(self.idx - 1);
                }
                return Some(self);
            }
            SelectResult::Cancelled => return self.cancel(),
            SelectResult::Pending => return Some(self),
        };
        self.answers[self.idx] = Some(ans);
        if n == 1 {
            return self.done();
        }
        if self.revisit || self.idx + 1 == n {
            self.show_review();
        } else {
            self.goto(self.idx + 1);
        }
        Some(self)
    }
}

/// The picker on screen for question `idx`.
fn picker(qs: &[AskQuestion], idx: usize, answers: &[Option<Answer>]) -> Select {
    let pos = (qs.len() > 1).then_some((idx + 1, qs.len()));
    ask_at(&qs[idx], pos, answers[idx].as_ref())
}

/// The labels of the picked options of an ask question.
fn picked_labels(q: &AskQuestion, picks: &[usize]) -> Vec<String> {
    picks.iter().filter_map(|i| q.options.get(*i)).map(|o| o.label.clone()).collect()
}
