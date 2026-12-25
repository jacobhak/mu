//! Asks and document reviews as one `Request`, and the commands a client sends besides a plain prompt.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::events::{
    ActionChoice, ActionInput, ActionSpec, Answer, Artifact, ArtifactKind, AskQuestion, ReviewRequest,
};
use mu_base::message::{Image, UserInput};
use mu_base::wire::{ClientLine, WireCommand};

use super::{Action, clip, hides, validate_prompt_text};
use crate::{MobileClient, MobileError, PasteRange, failed};

/// A request is offered only when its whole text fits here.
const MAX_REQUEST_BYTES: usize = 64 << 10;
const MAX_REPLY_BYTES: usize = 16 << 10;
const MAX_PREVIEW: usize = 1000;
impl MobileClient {
    /// A prompt the host expanded from the slash command `command`.
    pub(crate) fn submit_invocation(&self, text: String, command: String, steer: bool) -> Result<(), MobileError> {
        validate_prompt_text(&text, &[]).map_err(failed)?;
        self.send_input(UserInput { text, command: Some(command), literal: true, ..Default::default() }, steer)
    }

    fn send_input(&self, input: UserInput, steer: bool) -> Result<(), MobileError> {
        // The channel can accept a message just as the session disconnects. Wait for the retry buffer,
        // not for a network receipt, before letting the composer forget the draft.
        let (reply, result) = tokio::sync::oneshot::channel();
        self.dispatch(Action::Send { input, steer, reply }, None)?;
        result.blocking_recv().map_err(|_| failed("Session ended before sending"))?.map_err(failed)
    }
}

/// Raw bytes over all images of one message; the base64 line must stay below the agent's frame limit.
const MAX_IMAGE_BYTES: usize = 2 << 20;
const MAX_IMAGES: usize = 4;
const MAX_TITLE: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Question {
    pub header: String,
    pub context: String,
    pub text: String,
    pub options: Vec<String>,
    pub multi: bool,
    pub skippable: bool,
    /// What each option offers to inspect before choosing it, parallel to `options`.
    pub artifacts: Vec<Option<ArtifactRef>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ArtifactType {
    Image,
    Document,
    /// An `http(s)` address, opened only on the user's say-so.
    Web,
    /// A path or file the agent's machine has and this device cannot show.
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ArtifactRef {
    pub kind: ArtifactType,
    pub name: String,
    /// The address of a `Web` artifact, or the path on the agent's machine.
    pub target: String,
    pub bytes: u64,
    pub mime_type: String,
    /// The hash of the stored copy, for an image or document.
    pub blob: String,
}

impl ArtifactRef {
    fn of(a: &Artifact) -> Self {
        let kind = match a.kind {
            ArtifactKind::Image => ArtifactType::Image,
            ArtifactKind::Document => ArtifactType::Document,
            ArtifactKind::Link if a.is_url() => ArtifactType::Web,
            ArtifactKind::Link => ArtifactType::Remote,
        };
        Self {
            kind,
            name: plain(a.name(), 120),
            target: plain(&a.target, 500),
            bytes: a.bytes,
            mime_type: plain(&a.mime_type, 60),
            blob: plain(&a.blob, 100),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Request {
    pub id: u64,
    pub title: String,
    pub questions: Vec<Question>,
}

/// One question's answer: zero-based option picks, a free-text note or (without picks) a custom answer.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ReplyChoice {
    pub indices: Vec<u32>,
    pub text: String,
}

pub(super) enum Pending {
    Ask(Vec<AskQuestion>),
    Review(Vec<ActionSpec>),
}

pub(super) struct Offered {
    pub view: Request,
    pending: Pending,
}

fn visible(parts: &[&str]) -> Result<(), &'static str> {
    if parts.iter().map(|s| s.len()).sum::<usize>() > MAX_REQUEST_BYTES {
        return Err("it is too large to review here");
    }
    if parts.iter().any(|s| s.chars().any(|c| hides(c) && !matches!(c, '\n' | '\t'))) {
        return Err("its text has hidden characters");
    }
    Ok(())
}

pub(super) fn offer_ask(id: u64, questions: Vec<AskQuestion>) -> Result<Offered, &'static str> {
    if questions.is_empty() || questions.iter().any(|q| q.question.trim().is_empty()) {
        return Err("its questions are incomplete");
    }
    let mut parts: Vec<&str> = Vec::new();
    for q in &questions {
        parts.extend([q.question.as_str(), q.context.as_deref().unwrap_or(""), q.header.as_deref().unwrap_or("")]);
        for o in &q.options {
            parts.extend([
                o.label.as_str(),
                o.description.as_deref().unwrap_or(""),
                o.preview.as_deref().unwrap_or(""),
            ]);
        }
    }
    visible(&parts)?;
    let title = questions[0].header.clone().filter(|h| !h.trim().is_empty()).unwrap_or_else(|| "Question".into());
    let shown = questions
        .iter()
        .map(|q| {
            let header = q.header.as_deref().map(str::trim).unwrap_or("").to_owned();
            let context = q.context.as_deref().map(str::trim).unwrap_or("").to_owned();
            let text = q.question.clone();
            let options = q
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    let mut s = o.label.clone();
                    if q.recommended == Some(i) {
                        s.push_str(" (recommended)");
                    }
                    if let Some(d) = o.description.as_deref().filter(|d| !d.trim().is_empty()) {
                        s.push_str(&format!(" — {d}"));
                    }
                    if let Some(p) = o.preview.as_deref().filter(|p| !p.trim().is_empty()) {
                        s.push_str(&format!("\n{}", clip(p, MAX_PREVIEW)));
                    }
                    if let Some(a) = &o.artifact {
                        s.push_str(&format!("\n[{:?}: {}]", a.kind, clip(a.name(), 120)));
                    }
                    s
                })
                .collect();
            Question {
                header,
                context,
                text,
                options,
                multi: q.multi,
                skippable: q.skippable,
                artifacts: q.options.iter().map(|o| o.artifact.as_ref().map(ArtifactRef::of)).collect(),
            }
        })
        .collect();
    Ok(Offered { view: Request { id, title, questions: shown }, pending: Pending::Ask(questions) })
}

/// A review is offered only with its whole document: an approving action is never offered blind.
pub(super) fn offer_review(id: u64, r: ReviewRequest) -> Result<Offered, &'static str> {
    if r.content.trim().is_empty() {
        return Err("it has no text");
    }
    if r.actions.is_empty() {
        return Err("it has no actions");
    }
    let mut parts = vec![r.header.as_str(), r.title.as_str(), r.content.as_str(), r.note.as_deref().unwrap_or("")];
    parts.extend(r.actions.iter().map(|a| a.label.as_str()));
    visible(&parts)?;
    let header = r.header.trim().to_owned();
    let context = r.note.as_deref().map(str::trim).unwrap_or("").to_owned();
    let text = r.content.clone();
    let options = r
        .actions
        .iter()
        .map(|a| match (a.disabled, a.input) {
            (true, _) => format!("{} (unavailable)", a.label),
            (false, ActionInput::Required) => format!("{} (needs text)", a.label),
            _ => a.label.clone(),
        })
        .collect();
    let title =
        [r.header.as_str(), r.title.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
    let artifacts = vec![None; r.actions.len()];
    let view = Request {
        id,
        title,
        questions: vec![Question { header, context, text, options, multi: false, skippable: false, artifacts }],
    };
    Ok(Offered { view, pending: Pending::Review(r.actions) })
}

impl Offered {
    /// Closing it without an answer: a cancelled question, a dropped review.
    pub fn dismiss(&self, id: u64) -> ClientLine {
        match self.pending {
            Pending::Ask(_) => ClientLine::Command(WireCommand::Answer { id, answers: None }),
            Pending::Review(_) => ClientLine::Command(WireCommand::Dropped { id }),
        }
    }

    pub fn answer(&self, id: u64, replies: &[ReplyChoice]) -> Result<ClientLine, String> {
        if replies.iter().any(|r| r.text.len() > MAX_REPLY_BYTES) {
            return Err("answer text is too long".into());
        }
        let command = match &self.pending {
            Pending::Ask(questions) => WireCommand::Answer { id, answers: Some(ask_answers(questions, replies)?) },
            Pending::Review(actions) => WireCommand::Decided { id, choice: review_choice(actions, replies)? },
        };
        Ok(ClientLine::Command(command))
    }
}

fn picks(count: usize, multi: bool, r: &ReplyChoice) -> Result<Vec<usize>, String> {
    let mut seen = Vec::new();
    for &i in &r.indices {
        let i = i as usize;
        if i >= count {
            return Err(format!("option {i} does not exist"));
        }
        if seen.contains(&i) {
            return Err(format!("option {i} is picked twice"));
        }
        seen.push(i);
    }
    if !multi && seen.len() > 1 {
        return Err("only one option may be picked".into());
    }
    Ok(seen)
}

fn ask_answers(questions: &[AskQuestion], replies: &[ReplyChoice]) -> Result<Vec<Answer>, String> {
    if questions.len() != replies.len() {
        return Err(format!("expected {} answers, got {}", questions.len(), replies.len()));
    }
    questions
        .iter()
        .zip(replies)
        .enumerate()
        .map(|(n, (q, r))| {
            let chosen: Vec<String> =
                picks(q.options.len(), q.multi, r)?.into_iter().map(|i| q.options[i].label.clone()).collect();
            let note = r.text.trim();
            Ok(match (chosen.is_empty(), note.is_empty()) {
                (false, true) => Answer::Options(chosen),
                (false, false) => Answer::Noted { picks: chosen, note: note.into() },
                (true, false) => Answer::Custom(note.into()),
                (true, true) if q.skippable => Answer::Skipped,
                (true, true) => return Err(format!("question {} needs an answer", n + 1)),
            })
        })
        .collect()
}

fn review_choice(actions: &[ActionSpec], replies: &[ReplyChoice]) -> Result<ActionChoice, String> {
    let [r] = replies else { return Err("a review takes one choice".into()) };
    let chosen = picks(actions.len(), false, r)?;
    let [i] = chosen[..] else { return Err("pick one action".into()) };
    let a = &actions[i];
    if a.disabled {
        return Err(format!("{} is unavailable", a.label));
    }
    let note = r.text.trim();
    if a.input == ActionInput::Required && note.is_empty() {
        return Err(format!("{} needs text", a.label));
    }
    let text = (a.input != ActionInput::None && !note.is_empty()).then(|| note.to_owned());
    Ok(ActionChoice { id: a.id.clone(), text, model: None })
}

/// Text for a queue or job row: one line, no hidden characters.
pub(super) fn plain(s: &str, max: usize) -> String {
    let line: String = s.chars().map(|c| if hides(c) { ' ' } else { c }).collect();
    clip(&line.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

pub(super) fn encode_images(images: Vec<Vec<u8>>) -> Result<Vec<Image>, String> {
    if images.len() > MAX_IMAGES {
        return Err(format!("at most {MAX_IMAGES} images per message"));
    }
    if images.iter().map(Vec::len).sum::<usize>() > MAX_IMAGE_BYTES {
        return Err("images exceed 2 MiB in total: send smaller ones".into());
    }
    images
        .iter()
        .map(|b| {
            let mime = mu_base::image::sniff(b).ok_or("an attachment is not a png, jpeg, gif or webp image")?;
            Ok(Image { data: STANDARD.encode(b), mime_type: mime.into(), ..Default::default() })
        })
        .collect()
}

pub(super) fn valid_title(title: &str) -> Result<String, String> {
    let t = title.trim();
    if t.is_empty() || t.chars().count() > MAX_TITLE || t.chars().any(hides) {
        return Err(format!("title must be one visible line of at most {MAX_TITLE} characters"));
    }
    Ok(t.into())
}

impl MobileClient {
    /// Control actions need the controller; an answer needs the request still shown.
    pub(crate) fn dispatch(&self, action: Action, request: Option<u64>) -> Result<(), MobileError> {
        let state = self.state.lock().unwrap();
        let session = state.session.as_ref().ok_or_else(|| failed("Detached"))?;
        let view = session.view.borrow();
        if !view.ready {
            return Err(failed("Not connected to a session"));
        }
        match request {
            Some(id) if view.request.as_ref().map(|r| r.id) != Some(id) => {
                return Err(failed("This request is no longer pending"));
            }
            None if !view.control => return Err(failed("Not in control of a connected session")),
            _ => {}
        }
        session.input.try_send(action).map_err(|_| failed("Session busy or disconnected"))
    }
}

#[uniffi::export]
impl MobileClient {
    /// With `steer`, a running turn takes the message between tool calls; otherwise it queues behind the turn.
    pub fn submit_message(&self, text: String, images: Vec<Vec<u8>>, steer: bool) -> Result<(), MobileError> {
        self.submit_draft(text, images, Vec::new(), true, steer)
    }

    /// Paste bounds are half-open UTF-8 byte ranges in `text`; only a typed single-line draft may run as Bash.
    pub fn submit_draft(
        &self,
        text: String,
        images: Vec<Vec<u8>>,
        pasted: Vec<PasteRange>,
        literal: bool,
        steer: bool,
    ) -> Result<(), MobileError> {
        if text.trim().is_empty() && images.is_empty() {
            return Err(failed("Message is empty"));
        }
        let pasted: Vec<_> = pasted.into_iter().map(|r| r.start as usize..r.end as usize).collect();
        validate_prompt_text(&text, &pasted).map_err(failed)?;
        let images = encode_images(images).map_err(failed)?;
        self.send_input(UserInput { text, images, pasted, literal, ..Default::default() }, steer)
    }

    /// Aborts the running turn.
    pub fn interrupt(&self) -> Result<(), MobileError> {
        self.dispatch(Action::Interrupt, None)
    }

    /// Stops one running job, bash or subagent, by name.
    pub fn stop_job(&self, name: String) -> Result<(), MobileError> {
        self.dispatch(Action::StopJob(name), None)
    }

    pub fn take_newest_queued(&self) -> Result<(), MobileError> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.dispatch(Action::TakeNewestQueued(reply), None)?;
        result.blocking_recv().map_err(|_| failed("Session ended before taking back a message"))?.map_err(failed)
    }

    pub fn acknowledge_restored_drafts(&self, through: u64) {
        if let Some(session) = self.state.lock().unwrap().session.as_ref() {
            let _ = session.input.try_send(Action::AcknowledgeDrafts(through));
        }
    }

    pub fn clear_queue(&self) -> Result<(), MobileError> {
        self.dispatch(Action::ClearQueue, None)
    }

    pub fn rename(&self, title: String) -> Result<(), MobileError> {
        let title = valid_title(&title).map_err(failed)?;
        self.dispatch(Action::Rename(title), None)
    }

    /// One reply per question; for a review, one reply whose index is the action. No replies dismiss the request.
    pub fn respond(&self, id: u64, answers: Vec<ReplyChoice>) -> Result<(), MobileError> {
        {
            let state = self.state.lock().unwrap();
            let view = state.session.as_ref().map(|s| s.view.borrow().clone());
            if let Some(r) = view.and_then(|v| v.request).filter(|r| r.id == id && !answers.is_empty()) {
                if r.questions.len() != answers.len() {
                    return Err(failed("Answer every question"));
                }
                for (q, a) in r.questions.iter().zip(&answers) {
                    picks(q.options.len(), q.multi, a).map_err(failed)?;
                }
            }
        }
        self.dispatch(Action::Respond(id, answers), Some(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::AskOption;

    fn option(label: &str) -> AskOption {
        AskOption { label: label.into(), description: None, preview: None, kind: None, artifact: None }
    }

    fn question(labels: &[&str], multi: bool, skippable: bool) -> AskQuestion {
        AskQuestion {
            question: "Which?".into(),
            context: None,
            header: None,
            options: labels.iter().map(|l| option(l)).collect(),
            multi,
            recommended: None,
            confirm: false,
            skippable,
        }
    }

    fn reply(indices: &[u32], text: &str) -> ReplyChoice {
        ReplyChoice { indices: indices.to_vec(), text: text.into() }
    }

    #[test]
    fn images_are_sniffed_and_bounded() {
        let png = b"\x89PNG\r\n\x1a\nrest".to_vec();
        let out = encode_images(vec![png.clone()]).unwrap();
        assert_eq!(out[0].mime_type, "image/png");
        assert_eq!(STANDARD.decode(&out[0].data).unwrap(), png);
        assert!(encode_images(vec![b"plain text".to_vec()]).is_err());
        assert!(encode_images(vec![vec![0xFF, 0xD8, 0xFF]; MAX_IMAGES + 1]).is_err());
        let mut big = vec![0xFF, 0xD8, 0xFF];
        big.resize(MAX_IMAGE_BYTES + 1, 0);
        assert!(encode_images(vec![big]).is_err());
    }

    #[test]
    fn ask_answers_map_picks_notes_and_custom_text() {
        let qs = vec![
            question(&["a", "b", "c"], true, false),
            question(&["x", "y"], false, false),
            question(&["z"], false, true),
        ];
        let got = ask_answers(&qs, &[reply(&[2, 0], ""), reply(&[1], " because "), reply(&[], "")]).unwrap();
        assert!(matches!(&got[0], Answer::Options(p) if p == &["c", "a"]));
        assert!(matches!(&got[1], Answer::Noted { picks, note } if picks == &["y"] && note == "because"));
        assert!(matches!(got[2], Answer::Skipped));
        let got = ask_answers(&qs[..1], &[reply(&[], "other")]).unwrap();
        assert!(matches!(&got[0], Answer::Custom(t) if t == "other"));
    }

    #[test]
    fn ask_answers_reject_bad_replies() {
        let qs = vec![question(&["a", "b"], false, false)];
        for bad in [reply(&[2], ""), reply(&[0, 1], ""), reply(&[], "  ")] {
            assert!(ask_answers(&qs, &[bad]).is_err());
        }
        assert!(ask_answers(&qs, &[]).is_err());
        let multi = vec![question(&["a", "b"], true, false)];
        assert!(ask_answers(&multi, &[reply(&[1, 1], "")]).is_err());
    }
}
