//! What a tool call is, as facts: the kind of tool and what its arguments and its result say, with
//! no width and no text layout. `from_call` classifies a call from its name and arguments (while
//! they stream, every field is optional), and `from_result` adds what only the result knows. A UI
//! lays a kind out in its own way; `blocks` is the terminal's way (`ToolBlock::result`).

use super::parts::{Fact, answer_blocks, bash_facts, summary, todo_phases};
use super::{AskQ, Counted, DiffKind, Tone, ToolBlock};
use crate::text::diffview;
use mu_base::chart::Chart;
use mu_base::diagram::Diagram;
use mu_base::todo::Phase;
use mu_base::tool::{ToolMeta, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToolKind {
    Read {
        path: String,
        lines: usize,
        /// The mime type and byte count of an image read.
        image: Option<(String, u64)>,
        /// An image read whose note does not parse: the note as it stands.
        odd_image: Option<String>,
    },
    Write {
        path: String,
        /// The file written is a plan.
        plan: bool,
        lines: usize,
        diff: Option<String>,
    },
    Edit {
        path: String,
        diff: Option<String>,
        adds: usize,
        dels: usize,
    },
    Bash {
        command: String,
        timeout: Option<f64>,
        /// The command's own output.
        output: Vec<String>,
        exit: Option<i32>,
        wall: Option<f64>,
        /// The call only started the background job of that id.
        background: Option<String>,
        failed: bool,
        /// The footer facts a terminal card shows.
        facts: Vec<Fact>,
        /// The result has the tool's metadata; without it a result is plain text.
        recorded: bool,
    },
    Grep {
        pattern: String,
        n: usize,
    },
    Glob {
        pattern: String,
        n: usize,
    },
    Todo {
        phases: Vec<Phase>,
    },
    Ask {
        questions: Vec<AskQ>,
        answers: Vec<Option<String>>,
    },
    Chart(Chart),
    Diagram(Diagram),
    Present,
    Review {
        body: String,
        needs_fixes: bool,
    },
    Task {
        text: String,
    },
    /// Everything else: the built-ins with only a header target, MCP and plugin tools, and a tool
    /// with a built-in's name that is not the built-in.
    Other {
        name: String,
        text: String,
        target: String,
    },
}

fn text_arg(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").to_string()
}

impl ToolKind {
    /// The kind of a call as its arguments (possibly partial) show it. `builtin`: the agent runs its
    /// own tool of this name.
    pub fn from_call(name: &str, builtin: bool, args: &Value) -> ToolKind {
        let other =
            || ToolKind::Other { name: name.to_string(), text: String::new(), target: summary(name, args, None) };
        if !builtin {
            return other();
        }
        match name {
            "read" => ToolKind::Read { path: summary(name, args, None), lines: 0, image: None, odd_image: None },
            "write" => ToolKind::Write {
                path: summary(name, args, None),
                plan: false,
                lines: args["content"].as_str().map_or(0, |c| c.lines().count()),
                diff: None,
            },
            "edit" => ToolKind::Edit { path: summary(name, args, None), diff: None, adds: 0, dels: 0 },
            "bash" => ToolKind::Bash {
                command: text_arg(args, "command"),
                timeout: args["timeout"].as_f64(),
                output: Vec::new(),
                exit: None,
                wall: None,
                background: None,
                failed: false,
                facts: Vec::new(),
                recorded: false,
            },
            "grep" => ToolKind::Grep { pattern: text_arg(args, "pattern"), n: 0 },
            "glob" => ToolKind::Glob { pattern: text_arg(args, "pattern"), n: 0 },
            "todo" => ToolKind::Todo { phases: Vec::new() },
            "ask" => ToolKind::Ask { questions: ask_questions(args), answers: Vec::new() },
            "chart" => match mu_base::chart::parse(args) {
                Ok(c) => ToolKind::Chart(c),
                Err(_) => other(),
            },
            "diagram" => match mu_base::diagram::parse(args) {
                Ok(d) => ToolKind::Diagram(d),
                Err(_) => other(),
            },
            "present" => ToolKind::Present,
            "review" => ToolKind::Review { body: String::new(), needs_fixes: false },
            "task" => ToolKind::Task { text: String::new() },
            _ => other(),
        }
    }

    /// The kind once the call has its result.
    pub fn from_result(self, args: &Value, out: &ToolOutput) -> ToolKind {
        let file_path = match &out.meta {
            Some(ToolMeta::File(f)) if !f.path.is_empty() => Some(f.path.clone()),
            _ => None,
        };
        match self {
            ToolKind::Read { path, .. } => {
                let path = file_path.unwrap_or(path);
                // What the tool recorded; the text parse is for sessions written before it did.
                if let Some(ToolMeta::File(f)) = &out.meta {
                    if let Some(i) = &f.image {
                        return ToolKind::Read {
                            path,
                            lines: 0,
                            image: Some((i.mime.clone(), i.bytes)),
                            odd_image: None,
                        };
                    }
                    if let Some(lines) = f.lines {
                        return ToolKind::Read { path, lines, image: None, odd_image: None };
                    }
                }
                match image_of(&out.text) {
                    Some(Ok(image)) => ToolKind::Read { path, lines: 0, image: Some(image), odd_image: None },
                    Some(Err(note)) => ToolKind::Read { path, lines: 0, image: None, odd_image: Some(note) },
                    None => ToolKind::Read {
                        path,
                        lines: out.text.lines().count().saturating_sub(1),
                        image: None,
                        odd_image: None,
                    },
                }
            }
            ToolKind::Write { path, lines, .. } => ToolKind::Write {
                path: file_path.unwrap_or(path),
                plan: matches!(&out.meta, Some(ToolMeta::File(f)) if f.plan),
                lines,
                diff: out.display.clone(),
            },
            ToolKind::Edit { path, .. } => {
                let (adds, dels) = out.display.as_deref().map_or((0, 0), diffview::counts);
                ToolKind::Edit { path: file_path.unwrap_or(path), diff: out.display.clone(), adds, dels }
            }
            ToolKind::Bash { command, timeout, .. } => match &out.meta {
                Some(ToolMeta::Bash(m)) => {
                    // The command's own output ends where the tool said; nothing after it is parsed.
                    let end = m.output_end.min(out.text.len());
                    let mut body: Vec<&str> = out.text.get(..end).unwrap_or_default().lines().collect();
                    while body.last().is_some_and(|l| l.trim().is_empty()) {
                        body.pop();
                    }
                    ToolKind::Bash {
                        command,
                        timeout,
                        output: body.into_iter().map(str::to_string).collect(),
                        exit: m.exit_code,
                        wall: m.wall_secs,
                        background: m.background.clone(),
                        failed: out.is_error || m.failed(),
                        facts: bash_facts(m),
                        recorded: true,
                    }
                }
                _ => ToolKind::Other {
                    name: "bash".into(),
                    text: display_text(out, false),
                    target: summary("bash", args, None),
                },
            },
            ToolKind::Grep { pattern, .. } => ToolKind::Grep { pattern, n: searched(out) },
            ToolKind::Glob { pattern, .. } => ToolKind::Glob { pattern, n: searched(out) },
            ToolKind::Todo { .. } => ToolKind::Todo { phases: todo_phases(out.details.as_ref()).unwrap_or_default() },
            ToolKind::Ask { questions, .. } => {
                let ids: Vec<&str> = args["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|q| q["id"].as_str().unwrap_or(""))
                    .collect();
                let answers = match &out.meta {
                    Some(ToolMeta::Ask(a)) if a.answers.len() == ids.len() => a.answers.clone(),
                    _ => answer_blocks(&ids, &out.text),
                };
                ToolKind::Ask { questions, answers }
            }
            ToolKind::Review { .. } => ToolKind::Review {
                body: strip_model_notes(&out.text).to_string(),
                needs_fixes: match &out.meta {
                    Some(ToolMeta::Review(r)) => r.needs_fixes,
                    _ => out.text.starts_with("## Review: NEEDS FIXES"),
                },
            },
            ToolKind::Task { .. } => ToolKind::Task { text: display_text(out, true) },
            ToolKind::Other { name, target, .. } => ToolKind::Other { name, text: display_text(out, false), target },
            inline @ (ToolKind::Chart(_) | ToolKind::Diagram(_) | ToolKind::Present) => inline,
        }
    }

    /// The blocks of one finished call as the terminal draws them.
    pub fn blocks(&self, name: &str, args: &Value, out: &ToolOutput) -> Vec<ToolBlock> {
        let header = |failed: bool| ToolBlock::Header {
            name: name.to_string(),
            args: args.clone(),
            meta: out.meta.clone(),
            failed,
        };
        if let ToolKind::Bash { command, timeout, output, failed, facts, background, recorded: true, .. } = self {
            if let Some(id) = background {
                return vec![header(false), ToolBlock::BashBackground { id: id.clone() }];
            }
            return vec![ToolBlock::Bash {
                command: command.clone(),
                output: output.clone(),
                tone: if *failed { Tone::Error } else { Tone::Success },
                facts: facts.clone(),
                timeout: *timeout,
            }];
        }
        let mut blocks = vec![header(out.is_error)];
        if out.is_error {
            let err = display_text(out, false);
            if !err.is_empty() {
                blocks.push(ToolBlock::Error { text: err });
            }
            return blocks;
        }
        let diff_block = |path: &str, diff: &str, kind: DiffKind| {
            let lang = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_string();
            ToolBlock::Diff { path: path.to_string(), lang, diff: diff.to_string(), kind }
        };
        let body = match self {
            ToolKind::Write { plan: true, lines, .. } => ToolBlock::Plan { lines: *lines },
            ToolKind::Write { path, diff: Some(d), .. } => {
                blocks.clear();
                diff_block(path, d, DiffKind::Write)
            }
            ToolKind::Edit { path, diff: Some(d), .. } => {
                blocks.clear();
                diff_block(path, d, DiffKind::Edit)
            }
            ToolKind::Read { image: Some((mime, bytes)), .. } => ToolBlock::Image { mime: mime.clone(), bytes: *bytes },
            // An image read whose note does not parse still shows as one line.
            ToolKind::Read { odd_image: Some(note), .. } => {
                ToolBlock::Text { text: format!("image ({note}"), heading: false }
            }
            ToolKind::Read { lines, .. } => ToolBlock::Read { lines: *lines },
            ToolKind::Grep { n, .. } => ToolBlock::Count { what: Counted::Matches, n: *n },
            ToolKind::Glob { n, .. } => ToolBlock::Count { what: Counted::Files, n: *n },
            ToolKind::Review { body, needs_fixes } => ToolBlock::Review { md: body.clone(), needs_fixes: *needs_fixes },
            ToolKind::Ask { questions, answers } => {
                ToolBlock::Ask { questions: questions.clone(), answers: answers.clone() }
            }
            ToolKind::Chart(c) => ToolBlock::Chart(c.clone()),
            ToolKind::Diagram(d) => ToolBlock::Diagram(d.clone()),
            ToolKind::Present if let Some(record) = out.presented() => {
                blocks.clear();
                ToolBlock::Presented(record)
            }
            ToolKind::Task { text } => {
                if !text.is_empty() {
                    blocks.push(ToolBlock::Text { text: text.clone(), heading: true });
                }
                return blocks;
            }
            ToolKind::Other { text, .. } => {
                if !text.is_empty() {
                    blocks.push(ToolBlock::Text { text: text.clone(), heading: false });
                }
                return blocks;
            }
            ToolKind::Write { diff: None, .. } | ToolKind::Edit { diff: None, .. } => {
                let s = strip_file_tag(strip_model_notes(&out.text));
                if !s.is_empty() {
                    blocks.push(ToolBlock::Text { text: s.to_string(), heading: false });
                }
                return blocks;
            }
            ToolKind::Todo { phases } if !phases.is_empty() => ToolBlock::Todo { phases: phases.clone() },
            _ => {
                let s = display_text(out, false);
                if !s.is_empty() {
                    blocks.push(ToolBlock::Text { text: s, heading: false });
                }
                return blocks;
            }
        };
        blocks.push(body);
        blocks
    }
}

/// Human-facing body text of a tool result: `out.display` when provided, otherwise `out.text` with
/// model-only trailing notes stripped. Legacy async `task` results without `display` are empty.
fn display_text(out: &ToolOutput, is_task: bool) -> String {
    if let Some(d) = &out.display {
        return d.clone();
    }
    let s = strip_model_notes(&out.text);
    if is_task && s.starts_with("Started ") && s.contains("background job(s):") {
        return String::new();
    }
    s.to_string()
}

/// Strips trailing model-only blocks appended to a tool result (`<background-jobs>`, path notes).
pub fn strip_model_notes(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_end();
        if let Some(body) = trimmed.strip_suffix("</background-jobs>")
            && let Some(i) = body.rfind("<background-jobs>")
        {
            text = body[..i].trim_end();
            continue;
        }
        if let Some(body) = trimmed.strip_suffix(']')
            && let Some(i) = body.rfind("[mu: the relative path `")
        {
            text = body[..i].trim_end();
            continue;
        }
        return text;
    }
}

/// Strips a leading `[path#TAG]` hash header line (used by the model's `edit` tool).
pub fn strip_file_tag(text: &str) -> &str {
    if let Some((first, rest)) = text.split_once('\n')
        && first.starts_with('[')
        && first.ends_with(']')
        && first.contains('#')
    {
        return rest;
    }
    text
}

/// How many rows a `grep` or `glob` result lists: as recorded, else counted from the text.
fn searched(out: &ToolOutput) -> usize {
    match &out.meta {
        Some(ToolMeta::Search(s)) => s.n,
        _ => out.text.lines().count(),
    }
}

/// `Image: path (mime, n bytes)` as the read tool writes it: the mime and the size, or the note
/// as it stands when it does not read so.
pub(super) fn image_of(text: &str) -> Option<Result<(String, u64), String>> {
    let (_, kind) = text.strip_prefix("Image: ")?.rsplit_once(" (")?;
    let parsed = kind.strip_suffix(" bytes)").and_then(|k| k.rsplit_once(", ")).and_then(|(mime, n)| {
        let bytes = n.parse().ok()?;
        Some((mime.to_string(), bytes))
    });
    Some(parsed.ok_or_else(|| kind.to_string()))
}

fn ask_questions(args: &Value) -> Vec<AskQ> {
    args["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| AskQ {
            header: q["header"].as_str().filter(|h| !h.is_empty()).map(str::to_string),
            question: q["question"].as_str().unwrap_or("").to_string(),
            context: q["context"].as_str().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::tool::{AskMeta, FileMeta, ImageMeta, ReviewMeta, SearchMeta};
    use serde_json::json;

    fn with(meta: ToolMeta, text: &str) -> ToolOutput {
        let mut o = ToolOutput::ok(text);
        o.meta = Some(meta);
        o
    }

    fn read(out: &ToolOutput) -> ToolKind {
        ToolKind::from_call("read", true, &json!({"path": "a"})).from_result(&json!({}), out)
    }

    #[test]
    fn an_old_text_only_result_still_classifies() {
        let args = json!({"questions": [{"id": "a", "question": "Q?"}]});
        let classify =
            |name: &str, args: &Value, out: &ToolOutput| ToolKind::from_call(name, true, args).from_result(args, out);
        let img = classify("read", &json!({}), &ToolOutput::ok("Image: x.png (image/png, 16 bytes)"));
        assert!(matches!(img, ToolKind::Read { image: Some((m, 16)), .. } if m == "image/png"));
        assert!(matches!(read(&ToolOutput::ok("p\na\nb")), ToolKind::Read { lines: 2, .. }));
        assert!(matches!(classify("grep", &json!({}), &ToolOutput::ok("a\nb")), ToolKind::Grep { n: 2, .. }));
        assert!(matches!(
            classify("review", &json!({}), &ToolOutput::ok("## Review: NEEDS FIXES\n- x")),
            ToolKind::Review { needs_fixes: true, .. }
        ));
        let ask = classify("ask", &args, &ToolOutput::ok("User answers:\na: yes"));
        assert!(matches!(ask, ToolKind::Ask { answers, .. } if answers == [Some("a: yes".to_string())]));
    }

    #[test]
    fn a_held_back_old_result_classifies_as_the_full_one() {
        use mu_base::events::AgentEvent;
        let classify =
            |name: &str, out: &ToolOutput| ToolKind::from_call(name, true, &json!({})).from_result(&json!({}), out);
        let held = |name: &str, text: &str| {
            let mut events = [AgentEvent::ToolEnd { id: "1".into(), name: name.into(), output: ToolOutput::ok(text) }];
            mu_base::wire::compact_tools(&mut events, |_, _| "token".into());
            let [AgentEvent::ToolEnd { output, .. }] = events else { unreachable!() };
            output
        };
        for (name, text) in [("read", "p\na\nb"), ("grep", "a\nb"), ("glob", "a\nb\nc")] {
            let stub = held(name, text);
            assert!(mu_base::wire::deferred_tool(&stub).is_some() && stub.text.is_empty(), "{name}");
            assert_eq!(classify(name, &stub), classify(name, &ToolOutput::ok(text)), "{name}");
        }
        let image = "Image: x.png (image/png, 16 bytes)";
        assert_eq!(classify("read", &held("read", image)), classify("read", &ToolOutput::ok(image)));
        for (verdict, expected) in [("NEEDS FIXES", true), ("PASS", false)] {
            let stub = held("review", &format!("## Review: {verdict}\n- the finding"));
            assert!(stub.text.is_empty());
            assert!(
                matches!(classify("review", &stub), ToolKind::Review { needs_fixes, .. } if needs_fixes == expected)
            );
        }
        // The client reads the job from the launch note, so it is not held back.
        let launch = "Started background job bg_8.";
        let kept = held("bash", launch);
        assert_eq!((kept.text.as_str(), mu_base::wire::deferred_tool(&kept)), (launch, None));
    }

    #[test]
    fn a_recorded_fact_wins_over_the_text() {
        let file = |lines, image| ToolMeta::File(FileMeta { path: "p".into(), lines, image, ..Default::default() });
        let out = with(file(Some(7), None), "p\nonly one line");
        assert!(matches!(read(&out), ToolKind::Read { lines: 7, .. }));
        let image = Some(ImageMeta { mime: "image/jpeg".into(), bytes: 9 });
        let out = with(file(None, image), "no note in the text");
        assert!(matches!(read(&out), ToolKind::Read { image: Some((m, 9)), .. } if m == "image/jpeg"));
        let search = ToolMeta::Search(SearchMeta { what: "matches".into(), n: 5 });
        let grep = ToolKind::from_call("grep", true, &json!({})).from_result(&json!({}), &with(search, "a\nb"));
        assert!(matches!(grep, ToolKind::Grep { n: 5, .. }));
        let review = ToolMeta::Review(ReviewMeta { needs_fixes: true });
        let r =
            ToolKind::from_call("review", true, &json!({})).from_result(&json!({}), &with(review, "## Review: PASS"));
        assert!(matches!(r, ToolKind::Review { needs_fixes: true, .. }));
        let args = json!({"questions": [{"id": "a", "question": "Q?"}]});
        let ask = ToolMeta::Ask(AskMeta { answers: vec![Some("a: recorded".into())] });
        let a = ToolKind::from_call("ask", true, &args).from_result(&args, &with(ask, "User answers:\na: other"));
        assert!(matches!(a, ToolKind::Ask { answers, .. } if answers == [Some("a: recorded".to_string())]));
    }
}
