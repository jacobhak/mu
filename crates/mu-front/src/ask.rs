//! An ask in progress: its questions, the answer to each so far, and the picker on screen.

use tokio::sync::oneshot;

use crate::dialogs::Said;
use crate::keymap::{self, Keymap};
use crate::keys::Key;
use crate::select::{Hint, HintKey, Item, Select, SelectResult};
use mu_base::events::{Answer, Artifact, AskQuestion, PreviewKind};

/// How the options of a question with artifacts sit in the decision strip a front end draws for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripFlow {
    /// Side by side: Left and Right move.
    Row,
    /// One under another: Up and Down move.
    Column,
}

/// Whether any option of `q` carries an artifact.
pub fn has_artifacts(q: &AskQuestion) -> bool {
    q.options.iter().any(|o| o.artifact.is_some())
}

/// The question as a picker: its options, a free-text row, multi-select, the recommended choice
/// preselected. Single-select answers on the digit keys (`y`/`n` for a confirm), and a note can be
/// typed on the highlighted option (Tab, or Right). Options show their
/// descriptions in place.
pub fn ask_select(q: &AskQuestion) -> Select {
    ask_at(q, None, None, None, false)
}

/// Whether the front end can hand `a` to the system's opener: a web address anywhere, a file only on the machine the
/// agent runs on.
pub fn openable(a: &Artifact, remote: bool) -> bool {
    if a.is_url() {
        crate::open::web_page(&a.target)
    } else {
        !remote && crate::open::never_opened(&a.target).is_none()
    }
}

/// An artifact as the preview box of a picker that has no strip says it: where it is, and how to open it.
fn artifact_preview(a: &Artifact, remote: bool) -> String {
    use mu_base::events::ArtifactKind;
    let what = match a.kind {
        ArtifactKind::Image => "Image",
        ArtifactKind::Document => "Document",
        ArtifactKind::Link if a.is_url() => "Page",
        ArtifactKind::Link => "File",
    };
    let how = if openable(a, remote) {
        "o opens it"
    } else if a.is_url() {
        "cannot be opened from here"
    } else if remote {
        "on the agent's machine"
    } else {
        "not opened: it would run"
    };
    format!("{what}: {}\n({how})", a.target)
}

/// A question's picker: `pos` is its place among the questions (`k` of `n`) for the title, and
/// `prior` its earlier answer, preselected so a revisit shows it. In a `strip` (a question with artifacts, single
/// choice) the free-text and skip rows follow the options, and a note goes with Tab. Without
/// one, an option's artifact is named in its preview, and `o` opens it (`remote`: the agent's files are not here).
fn ask_at(
    q: &AskQuestion,
    pos: Option<(usize, usize)>,
    prior: Option<&Answer>,
    strip: Option<StripFlow>,
    remote: bool,
) -> Select {
    let strip = strip.filter(|_| has_artifacts(q) && !q.multi && !q.confirm);
    let items: Vec<Item> = q
        .options
        .iter()
        .enumerate()
        .map(|(i, o)| Item {
            label: if q.recommended == Some(i) { format!("{} (Recommended)", o.label) } else { o.label.clone() },
            detail: o.description.clone().unwrap_or_default(),
        })
        .collect();
    let previews = q
        .options
        .iter()
        .map(|o| match (&o.preview, &o.artifact) {
            (preview, Some(a)) if strip.is_none() => {
                let named = artifact_preview(a, remote);
                Some(preview.as_ref().map_or(named.clone(), |p| format!("{p}\n\n{named}")))
            }
            (preview, _) => preview.clone(),
        })
        .collect();
    let kinds = q
        .options
        .iter()
        .map(|o| {
            o.kind.or((o.preview.is_none() && o.artifact.is_some() && strip.is_none()).then_some(PreviewKind::Text))
        })
        .collect();
    let title = q.header.as_ref().map_or(q.question.clone(), |h| format!("{h}: {}", q.question));
    let title = match pos {
        Some((k, n)) => format!("{k}/{n} · {title}"),
        None => title,
    };
    let back = pos.is_some_and(|(k, _)| k > 1);
    let mut s = Select::new(&title, items)
        .context(q.context.as_deref().unwrap_or(""))
        .previews(previews)
        .preview_kinds(kinds)
        .notes()
        .unfiltered()
        .described()
        .back_keys(back)
        .hint(ask_hint(q, pos, strip, remote));
    s = s.free_text("Other (type your own)");
    if q.skippable {
        s = s.skip_row("Skip");
    }
    if strip == Some(StripFlow::Row) {
        s = s.horizontal();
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
fn ask_hint(q: &AskQuestion, pos: Option<(usize, usize)>, strip: Option<StripFlow>, remote: bool) -> Hint {
    let mut hint = if let Some(flow) = strip {
        let moves = if flow == StripFlow::Row { "←→" } else { "↑↓" };
        Hint::of(&[(moves, "move"), ("Enter", "choose")])
            .then(&format!("1–{}", q.options.len().min(9)), "pick")
            .then("Tab", "note")
    } else if q.multi {
        Hint::of(&[("↑↓", "move"), ("Space", "mark"), ("Tab/→", "note"), ("Enter", "submit")])
    } else if q.confirm {
        Hint::of(&[("y", "yes"), ("n", "no"), ("Enter", "choose"), ("Tab/→", "note")])
    } else {
        Hint::of(&[("↑↓", "move"), ("Enter", "choose")])
            .then(&format!("1–{}", q.options.len().min(9)), "pick")
            .then("Tab/→", "note")
    };
    if pos.is_some_and(|(k, _)| k > 1) {
        hint = hint.then(if strip == Some(StripFlow::Row) { "⇧Tab" } else { "← / ⇧Tab" }, "back");
    }
    if strip.is_none() && q.options.iter().filter_map(|o| o.artifact.as_ref()).any(|a| openable(a, remote)) {
        hint = hint.then_action(&keymap::OVERLAY_OPEN_ARTIFACT, "open");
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
    /// The front end draws a question whose options carry artifacts as a decision strip, options laid out this way.
    strip: Option<StripFlow>,
    /// The agent runs on another machine: its files are not here to open.
    remote: bool,
    /// The artifact the user asked to open (`o`), for the front end to take (`take_open`).
    open: Option<Artifact>,
}

impl AskState {
    pub fn new(qs: Vec<AskQuestion>, reply: oneshot::Sender<Option<Vec<Answer>>>) -> Self {
        let answers = vec![None; qs.len()];
        let sel = picker(&qs, 0, &answers, None, false);
        AskState {
            qs,
            idx: 0,
            answers,
            sel,
            review: false,
            revisit: false,
            reply: Some(reply),
            said: None,
            strip: None,
            remote: false,
            open: None,
        }
    }

    /// The agent runs on another machine and this front end cannot fetch its files (the terminal): a file artifact is
    /// named, `o` does nothing and the hint does not offer it. The desktop app does not set this: it opens a copy.
    pub fn with_remote(mut self, remote: bool) -> Self {
        if self.remote != remote {
            self.remote = remote;
            self.sel = picker(&self.qs, self.idx, &self.answers, self.strip, remote);
        }
        self
    }

    /// The artifact the user asked to open since the last call.
    pub fn take_open(&mut self) -> Option<Artifact> {
        self.open.take()
    }

    /// Draws the questions that have artifacts as a decision strip (see `strip`).
    pub fn with_strip(mut self, flow: StripFlow) -> Self {
        self.set_strip(Some(flow));
        self
    }

    /// Changes how the strip lays its options out, or turns it off. The highlighted option stays.
    pub fn set_strip(&mut self, flow: Option<StripFlow>) {
        if self.strip == flow {
            return;
        }
        self.strip = flow;
        if !self.review {
            let at = self.sel.sel;
            self.sel = picker(&self.qs, self.idx, &self.answers, self.strip, self.remote);
            self.sel.sel = at.min(self.qs[self.idx].options.len().saturating_sub(1));
        }
    }

    /// How the question on screen is drawn as a strip: `None` for a question with no artifacts, a multiple choice, and
    /// the review.
    pub fn strip(&self) -> Option<StripFlow> {
        let q = &self.qs[self.idx];
        self.strip.filter(|_| !self.review && has_artifacts(q) && !q.multi && !q.confirm)
    }

    /// The option the strip highlights and its artifact, if it has one.
    pub fn shown_artifact(&self) -> Option<(usize, &Artifact)> {
        self.strip()?;
        let i = self.sel.highlighted()?;
        Some((i, self.qs[self.idx].options.get(i)?.artifact.as_ref()?))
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
        self.sel = picker(&self.qs, idx, &self.answers, self.strip, self.remote);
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
        if !self.review
            && !self.sel.is_typing()
            && km.hit(&keymap::OVERLAY_OPEN_ARTIFACT, &k)
            && let Some(i) = self.sel.highlighted()
            && let Some(a) = self.qs[self.idx].options.get(i).and_then(|o| o.artifact.as_ref())
        {
            if openable(a, self.remote) {
                self.open = Some(a.clone());
            }
            return Some(self);
        }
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
fn picker(
    qs: &[AskQuestion],
    idx: usize,
    answers: &[Option<Answer>],
    strip: Option<StripFlow>,
    remote: bool,
) -> Select {
    let pos = (qs.len() > 1).then_some((idx + 1, qs.len()));
    ask_at(&qs[idx], pos, answers[idx].as_ref(), strip, remote)
}

/// The labels of the picked options of an ask question.
fn picked_labels(q: &AskQuestion, picks: &[usize]) -> Vec<String> {
    picks.iter().filter_map(|i| q.options.get(*i)).map(|o| o.label.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyCode;
    use mu_base::events::{ArtifactKind, AskOption};

    fn option(label: &str, artifact: bool) -> AskOption {
        let artifact = artifact.then(|| Artifact {
            kind: ArtifactKind::Link,
            target: format!("https://example.com/{label}"),
            blob: String::new(),
            bytes: 0,
            mime_type: String::new(),
        });
        AskOption { label: label.into(), description: None, preview: None, kind: None, artifact }
    }

    fn question(artifacts: bool) -> AskQuestion {
        AskQuestion {
            question: "Which?".into(),
            context: None,
            header: None,
            options: ["A", "B", "C"].map(|l| option(l, artifacts)).to_vec(),
            multi: false,
            recommended: None,
            confirm: false,
            skippable: true,
        }
    }

    fn press(a: AskState, code: KeyCode) -> AskState {
        a.key(Key::plain(code), &Keymap::defaults()).0.expect("still open")
    }

    #[test]
    fn a_strip_has_the_other_and_skip_rows_after_its_options_and_the_artifact_follows_the_highlight() {
        let (tx, _rx) = oneshot::channel();
        let a = AskState::new(vec![question(true)], tx).with_strip(StripFlow::Row);
        assert_eq!(a.select().items.len(), 3);
        assert!(a.select().free.is_some() && a.select().skip.is_some(), "Other and Skip are offered");
        assert_eq!(a.shown_artifact().map(|(i, x)| (i, x.name())), Some((0, "https://example.com/A")));
        let a = press(press(a, KeyCode::Right), KeyCode::Right);
        assert_eq!(a.shown_artifact().map(|(i, _)| i), Some(2));
        let a = press(a, KeyCode::Right);
        assert_eq!(a.select().rows()[a.select().sel], crate::select::Row::Free, "→ goes on to Other");
        assert!(a.shown_artifact().is_none(), "no option is highlighted on it");
        let a = press(press(a, KeyCode::Right), KeyCode::Right);
        assert_eq!(a.shown_artifact().map(|(i, _)| i), Some(0), "wraps past Skip");
        let a = press(a, KeyCode::Left);
        assert_eq!(a.select().rows()[a.select().sel], crate::select::Row::Skip);
    }

    #[test]
    fn other_takes_a_typed_answer_and_skip_declines_in_a_strip() {
        let (tx, mut rx) = oneshot::channel();
        let mut a = AskState::new(vec![question(true)], tx).with_strip(StripFlow::Column);
        for _ in 0..3 {
            a = press(a, KeyCode::Down);
        }
        a = press(a, KeyCode::Enter);
        a = press(a, KeyCode::Char('h'));
        a = press(a, KeyCode::Char('i'));
        let (rest, said) = a.key(Key::plain(KeyCode::Enter), &Keymap::defaults());
        assert!(rest.is_none() && said.is_some());
        match rx.try_recv() {
            Ok(Some(answers)) => assert!(matches!(&answers[0], Answer::Custom(t) if t == "hi"), "{answers:?}"),
            other => panic!("{other:?}"),
        }
        let (tx, mut rx) = oneshot::channel();
        let mut a = AskState::new(vec![question(true)], tx).with_strip(StripFlow::Column);
        for _ in 0..4 {
            a = press(a, KeyCode::Down);
        }
        let (rest, _) = a.key(Key::plain(KeyCode::Enter), &Keymap::defaults());
        assert!(rest.is_none());
        match rx.try_recv() {
            Ok(Some(answers)) => assert!(matches!(&answers[0], Answer::Skipped), "{answers:?}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_column_moves_on_up_and_down_and_a_digit_answers() {
        let (tx, mut rx) = oneshot::channel();
        let a = AskState::new(vec![question(true)], tx).with_strip(StripFlow::Column);
        let a = press(a, KeyCode::Down);
        assert_eq!(a.shown_artifact().map(|(i, _)| i), Some(1));
        let (rest, said) = a.key(Key::plain(KeyCode::Char('3')), &Keymap::defaults());
        assert!(rest.is_none() && said.is_some());
        match rx.try_recv() {
            Ok(Some(answers)) => assert!(matches!(&answers[0], Answer::Options(p) if p == &vec!["C".to_string()])),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_question_without_artifacts_keeps_its_dialog_and_a_strip_not_asked_for_is_not_drawn() {
        let (tx, _rx) = oneshot::channel();
        let plain = AskState::new(vec![question(false)], tx).with_strip(StripFlow::Row);
        assert!(plain.strip().is_none() && plain.shown_artifact().is_none());
        assert!(plain.select().free.is_some() && plain.select().skip.is_some());
        let (tx, _rx) = oneshot::channel();
        let none = AskState::new(vec![question(true)], tx);
        assert!(none.strip().is_none(), "the terminal draws no strip");
        assert!(none.select().free.is_some());
        let (tx, _rx) = oneshot::channel();
        let mut multi = question(true);
        multi.multi = true;
        assert!(AskState::new(vec![multi], tx).with_strip(StripFlow::Row).strip().is_none());
    }

    #[test]
    fn changing_the_flow_keeps_the_highlight() {
        let (tx, _rx) = oneshot::channel();
        let a = AskState::new(vec![question(true)], tx).with_strip(StripFlow::Row);
        let mut a = press(a, KeyCode::Right);
        a.set_strip(Some(StripFlow::Column));
        assert_eq!(a.strip(), Some(StripFlow::Column));
        assert_eq!(a.shown_artifact().map(|(i, _)| i), Some(1));
        assert!(a.select().hint.is_some());
    }
}
