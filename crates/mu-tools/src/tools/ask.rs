use super::{ToolCtx, Tools};
use mu_base::events::{AgentEvent, Answer, Artifact, AskOption, AskQuestion, PreviewKind};
use mu_base::tool::ToolOutput;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot;

#[derive(Deserialize)]
pub struct Args {
    questions: Vec<Q>,
}

#[derive(Deserialize)]
struct Q {
    id: String,
    question: String,
    header: Option<String>,
    context: Option<String>,
    options: Option<Vec<O>>,
    #[serde(default)]
    multi: bool,
    #[serde(default)]
    confirm: bool,
    recommended: Option<usize>,
}

#[derive(Deserialize)]
struct O {
    label: String,
    description: Option<String>,
    preview: Option<String>,
    kind: Option<PreviewKind>,
    artifact: Option<String>,
}

pub fn description() -> &'static str {
    include_str!("../prompts/ask-tool.md")
}

pub fn schema() -> Value {
    json!({"type":"object","properties":{"questions":{"type":"array","minItems":1,"items":{"type":"object","properties":{
        "id":{"type":"string"},
        "question":{"type":"string","description":"the decision, as one clear question"},
        "header":{"type":"string","description":"2-3 word topic label"},
        "context":{"type":"string","description":"the user may not have followed your work: say what you found or are doing, why this needs their decision, and what depends on it, in 1-4 sentences with concrete names (files, values, results); shown above the question"},
        "options":{"type":"array","minItems":2,"items":{"type":"object","properties":{
            "label":{"type":"string"},"description":{"type":"string"},"preview":{"type":"string"},
            "kind":{"type":"string","enum":["code","diff","layout","text"],"description":"what preview holds; guessed when omitted"},
            "artifact":{"type":"string","description":"something to inspect before choosing this option: the path of an image (png, jpeg, gif, webp), of a markdown or plain text file, or a URL; any other file or page is offered to open in the system's app"}},"required":["label"]}},
        "multi":{"type":"boolean"},
        "confirm":{"type":"boolean","description":"yes/no question: omit options, the picker offers Yes and No"},
        "recommended":{"type":"integer","description":"0-based default option index"}},
        "required":["id","question"]}}},"required":["questions"]})
}

/// A question needs either options (at least two) or `confirm`, never both.
fn check(q: &Q) -> Result<(), String> {
    let id = &q.id;
    match &q.options {
        Some(_) if q.confirm => Err(format!("{id}: a confirm question takes no options")),
        None if !q.confirm => Err(format!("{id}: needs options (at least two), or confirm: true")),
        Some(o) if o.len() < 2 => Err(format!("{id}: needs at least two options")),
        _ if q.confirm && q.multi => Err(format!("{id}: a confirm question cannot be multi")),
        _ if q.confirm && q.recommended.is_some_and(|r| r > 1) => {
            Err(format!("{id}: recommended of a confirm question is 0 (yes) or 1 (no)"))
        }
        _ => Ok(()),
    }
}

/// Each option's artifact, loaded: a path that cannot be read fails the whole call, so the model hears of it.
fn artifacts(tools: &Tools, qs: &[Q]) -> Result<Vec<Vec<Option<Artifact>>>, String> {
    let load = |q: &Q, o: &O| -> Result<Option<Artifact>, String> {
        let Some(arg) = o.artifact.as_deref().filter(|a| !a.trim().is_empty()) else { return Ok(None) };
        let loaded = mu_base::artifact::load(arg, |p| tools.abs(p));
        loaded.map(Some).map_err(|e| format!("{}: option {:?}: {e}", q.id, o.label))
    };
    qs.iter().map(|q| q.options.iter().flatten().map(|o| load(q, o)).collect()).collect()
}

fn question(q: &Q, artifacts: &[Option<Artifact>]) -> AskQuestion {
    let option = |label: &str, description: Option<String>, preview: Option<String>, kind: Option<PreviewKind>| {
        AskOption { label: label.into(), description, preview, kind, artifact: None }
    };
    let options = match &q.options {
        _ if q.confirm => vec![option("Yes", None, None, None), option("No", None, None, None)],
        Some(o) => o
            .iter()
            .enumerate()
            .map(|(i, o)| AskOption {
                artifact: artifacts.get(i).cloned().flatten(),
                ..option(&o.label, o.description.clone(), o.preview.clone().filter(|p| !p.trim().is_empty()), o.kind)
            })
            .collect(),
        None => Vec::new(),
    };
    AskQuestion {
        question: q.question.clone(),
        context: q.context.clone().filter(|c| !c.trim().is_empty()),
        header: q.header.clone(),
        options,
        multi: q.multi,
        recommended: q.recommended,
        confirm: q.confirm,
        skippable: true,
    }
}

/// The picked labels as the model reads them: `yes`/`no` for a confirm, `[a, b]` for multi.
fn pick_text(q: &Q, picks: &[String]) -> String {
    let word = |l: &str| if q.confirm { l.to_lowercase() } else { l.to_string() };
    match picks {
        [] => "[]".into(),
        _ if q.multi => format!("[{}]", picks.iter().map(|l| word(l)).collect::<Vec<_>>().join(", ")),
        [first, ..] => word(first),
    }
}

fn format_answer(q: &Q, a: &Answer) -> String {
    let id = &q.id;
    match a {
        Answer::Cancelled => format!("{id}: (cancelled)"),
        Answer::Skipped => format!("{id}: (skipped)"),
        Answer::Custom(t) => format!("{id}: \"{t}\""),
        Answer::Options(o) => format!("{id}: {}", pick_text(q, o)),
        Answer::Noted { picks, note } => format!("{id}: {} — note: \"{note}\"", pick_text(q, picks)),
    }
}

impl Tools {
    pub async fn ask(&self, a: Args, ctx: &ToolCtx) -> ToolOutput {
        if let Err(e) = a.questions.iter().try_for_each(check) {
            return ToolOutput::err(e);
        }
        let loaded = match artifacts(self, &a.questions) {
            Ok(l) => l,
            Err(e) => return ToolOutput::err(e),
        };
        let questions: Vec<AskQuestion> = a.questions.iter().zip(&loaded).map(|(q, l)| question(q, l)).collect();
        let (tx, rx) = oneshot::channel();
        let _ = ctx.events.send(AgentEvent::Ask { questions, reply: tx });
        let answers = tokio::select! {
            r = rx => r.ok().flatten(),
            _ = ctx.cancel.cancelled() => None,
        };
        // A dismissed dialog ends the turn like Esc on a running one; the model hears nothing of it.
        let Some(answers) = answers.filter(|a| !a.iter().any(|x| matches!(x, Answer::Cancelled))) else {
            ctx.cancel.cancel();
            return ToolOutput::err("Ask cancelled");
        };
        let lines: Vec<String> = a.questions.iter().zip(&answers).map(|(q, ans)| format_answer(q, ans)).collect();
        let mut out = ToolOutput::ok(format!("User answers:\n{}", lines.join("\n")));
        out.meta = Some(mu_base::tool::ToolMeta::Ask(mu_base::tool::AskMeta {
            answers: lines.into_iter().map(Some).collect(),
        }));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(v: Value) -> Args {
        serde_json::from_value(v).expect("args parse")
    }

    fn opts(labels: &[&str]) -> Value {
        labels.iter().map(|l| json!({"label": l})).collect()
    }

    #[test]
    fn old_style_call_still_parses_and_formats() {
        let a = parse(json!({"questions": [
            {"id": "pick", "question": "Which?", "options": [{"label": "A"}, {"label": "B", "description": "d"}], "recommended": 1},
            {"id": "many", "question": "Which?", "options": opts(&["X", "Y"]), "multi": true}
        ]}));
        assert!(a.questions.iter().all(|q| check(q).is_ok()));
        let qs: Vec<AskQuestion> = a.questions.iter().map(|q| question(q, &[])).collect();
        assert!(qs.iter().all(|q| !q.confirm && q.options.iter().all(|o| o.preview.is_none())));
        assert_eq!(format_answer(&a.questions[0], &Answer::Options(vec!["B".into()])), "pick: B");
        assert_eq!(format_answer(&a.questions[1], &Answer::Options(vec!["X".into(), "Y".into()])), "many: [X, Y]");
        assert_eq!(format_answer(&a.questions[0], &Answer::Custom("mine".into())), "pick: \"mine\"");
        assert_eq!(format_answer(&a.questions[0], &Answer::Cancelled), "pick: (cancelled)");
        assert_eq!(format_answer(&a.questions[0], &Answer::Skipped), "pick: (skipped)");
        assert!(qs.iter().all(|q| q.skippable));
    }

    #[test]
    fn schema_accepts_preview_confirm_and_optional_options() {
        let a = parse(json!({"questions": [
            {"id": "layout", "question": "Which layout?", "options": [
                {"label": "Stacked", "description": "one column", "preview": "┌──┐\n│  │\n└──┘"},
                {"label": "Split"}
            ]},
            {"id": "go", "question": "Ship it?", "confirm": true, "recommended": 1}
        ]}));
        assert!(a.questions.iter().all(|q| check(q).is_ok()));
        let qs: Vec<AskQuestion> = a.questions.iter().map(|q| question(q, &[])).collect();
        assert_eq!(qs[0].options[0].preview.as_deref(), Some("┌──┐\n│  │\n└──┘"));
        assert!(qs[1].confirm);
        let labels: Vec<&str> = qs[1].options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["Yes", "No"]);
        assert_eq!(schema()["properties"]["questions"]["items"]["required"], json!(["id", "question"]));
    }

    #[test]
    fn rejects_malformed_questions() {
        let bad = |v: Value| check(&parse(json!({"questions": [v]})).questions[0]);
        let base = |extra: Value| {
            let mut v = json!({"id": "q", "question": "?"});
            v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            v
        };
        assert!(bad(base(json!({}))).unwrap_err().contains("needs options"));
        assert!(bad(base(json!({"options": opts(&["only"])}))).unwrap_err().contains("at least two"));
        assert!(bad(base(json!({"options": opts(&["a", "b"]), "confirm": true}))).unwrap_err().contains("no options"));
        assert!(bad(base(json!({"confirm": true, "recommended": 2}))).unwrap_err().contains("0 (yes)"));
        assert!(bad(base(json!({"confirm": true, "multi": true}))).unwrap_err().contains("multi"));
        assert!(bad(base(json!({"confirm": true}))).is_ok());
    }

    #[test]
    fn notes_attach_to_single_multi_and_confirm_answers() {
        let a = parse(json!({"questions": [
            {"id": "s", "question": "?", "options": opts(&["Skip", "Keep"])},
            {"id": "m", "question": "?", "options": opts(&["X", "Y"]), "multi": true},
            {"id": "c", "question": "?", "confirm": true}
        ]}));
        let note = |picks: &[&str], n: &str| Answer::Noted {
            picks: picks.iter().map(|s| s.to_string()).collect(),
            note: n.into(),
        };
        assert_eq!(format_answer(&a.questions[0], &note(&["Skip"], "tests later")), "s: Skip — note: \"tests later\"");
        assert_eq!(format_answer(&a.questions[1], &note(&["X", "Y"], "both")), "m: [X, Y] — note: \"both\"");
        assert_eq!(format_answer(&a.questions[2], &note(&["No"], "because")), "c: no — note: \"because\"");
        assert_eq!(format_answer(&a.questions[2], &Answer::Options(vec!["Yes".into()])), "c: yes");
        assert_eq!(format_answer(&a.questions[2], &Answer::Custom("maybe".into())), "c: \"maybe\"");
    }

    fn files(files: &[(&str, &[u8])]) -> Tools {
        let dir = std::env::temp_dir().join(format!("mu-ask-artifact-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let mut tools = Tools::for_test();
        tools.cwd = dir;
        tools
    }

    #[test]
    fn an_artifact_is_loaded_per_option_and_reaches_the_event() {
        let png: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        let tools = files(&[("a.png", png), ("n.md", b"# hi")]);
        let a = parse(json!({"questions": [{"id": "q", "question": "?", "options": [
            {"label": "A", "artifact": "a.png"},
            {"label": "B", "artifact": "n.md"},
            {"label": "C", "artifact": "https://example.com/x"},
            {"label": "D"}
        ]}]}));
        let loaded = artifacts(&tools, &a.questions).unwrap();
        let q = question(&a.questions[0], &loaded[0]);
        let kinds: Vec<_> = q.options.iter().map(|o| o.artifact.as_ref().map(|a| a.kind)).collect();
        use mu_base::events::ArtifactKind::{Document, Image, Link};
        assert_eq!(kinds, [Some(Image), Some(Document), Some(Link), None]);
        assert!(
            schema()["properties"]["questions"]["items"]["properties"]["options"]["items"]["properties"]["artifact"]
                .is_object()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_missing_artifact_fails_the_call_before_anything_is_asked() {
        let tools = files(&[]);
        let (events, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = ToolCtx {
            events,
            cancel: Default::default(),
            call_id: "c".into(),
            mode: None,
            wait_interrupt: None,
            command_secret: None,
        };
        let a = parse(json!({"questions": [{"id": "pick", "question": "?", "options": [
            {"label": "A", "artifact": "gone.png"}, {"label": "B"}
        ]}]}));
        let out = tools.ask(a, &ctx).await;
        assert!(out.is_error, "{}", out.text);
        let text = &out.text;
        assert!(text.contains("pick") && text.contains("gone.png"), "{text}");
        assert!(rx.try_recv().is_err(), "no dialog was opened");
    }

    #[test]
    fn context_reaches_the_event_and_blank_context_is_dropped() {
        let a = parse(json!({"questions": [
            {"id": "a", "question": "?", "context": "why it matters", "confirm": true},
            {"id": "b", "question": "?", "context": "  \n", "confirm": true},
            {"id": "c", "question": "?", "confirm": true}
        ]}));
        let qs: Vec<AskQuestion> = a.questions.iter().map(|q| question(q, &[])).collect();
        assert_eq!(qs[0].context.as_deref(), Some("why it matters"));
        assert!(qs[1].context.is_none() && qs[2].context.is_none());
        assert!(schema()["properties"]["questions"]["items"]["properties"]["context"].is_object());
    }
}
