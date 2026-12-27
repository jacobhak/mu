//! How a tool call reads on a phone: a one-line title, the call's input and its output, with escape sequences and
//! hidden characters removed and noisy JSON folded into short `key: value` lines.

use mu_base::tool::ToolOutput;
use mu_base::wire::deferred_tool;
use mu_front::block::kind::{strip_file_tag, strip_model_notes};
use mu_front::block::present::{Activity, Severity, one_line as safe_line, present};
use mu_front::block::{Block, Call as LiveCall, CallState, LiveOutput, ToolKind};
use serde_json::Value;
use std::time::Instant;

use crate::presentations::{NativeChart, NativeDiagram, RichResult};
use crate::wire::hides;

/// What one tool run keeps, in bytes. Output beyond it keeps its start and its end.
const OUTPUT_HEAD: usize = 12 << 10;
const OUTPUT_TAIL: usize = 24 << 10;
pub(crate) const INPUT_MAX: usize = 6 << 10;
const STRING_MAX: usize = 240;
const TITLE_MAX: usize = 120;
const FACTS_MAX: usize = 200;
const JSON_PARSE_MAX: usize = 256 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ToolStatus {
    Running,
    Done,
    Failed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ToolRun {
    pub id: String,
    pub name: String,
    /// The command, path or pattern the call is about, on one line.
    pub title: String,
    /// The command or file content, never the model's argument envelope.
    pub input: String,
    pub detail: bool,
    pub output: String,
    pub status: ToolStatus,
    /// What the call does, as a person says it: `Read`, `Ran`, `Started`.
    pub label: String,
    /// The compact row's facts, joined with ` · `: the state, counts, time, exit code.
    pub facts: String,
    /// `read`, `search`, `change`, `command`, `delegate`, `wait`, `status` or `other`.
    pub activity: String,
    /// The one job this call is about, when it names exactly one.
    pub job: Option<String>,
    /// Live activity belongs to the job, not to the already finished launch or poll.
    pub live_job: Option<String>,
    pub live_job_started_ms: Option<i64>,
    /// A command that ended with a non-zero exit.
    pub warning: bool,
    /// The call waits on the person (`ask`, a terminal), so it ends a group of calls.
    pub barrier: bool,
    pub rich: Option<RichResult>,
    /// The file a finished `read`, `write` or `edit` was about, as the host names it.
    pub file: Option<String>,
    /// The output is not here: `load_tool_result` fetches it with this token.
    pub deferred: Option<String>,
    /// The `deferred` token the loaded output was fetched with.
    pub loaded_token: Option<String>,
}

/// A call as it started, kept until its result arrives.
#[derive(Clone, Debug)]
pub(crate) struct Call {
    pub name: String,
    pub builtin: bool,
    pub args: Value,
    chart: Option<NativeChart>,
    diagram: Option<NativeDiagram>,
}

impl Call {
    pub(crate) fn new(name: String, builtin: bool, args: Value) -> Self {
        Self { name, builtin, args, chart: None, diagram: None }
    }

    /// A result without a start: nothing is known about its arguments.
    pub(crate) fn unseen(name: &str) -> Self {
        Self::new(name.to_owned(), true, Value::Null)
    }

    /// A frame can be larger than the entire retained transcript. Keep only the subject of oversized calls;
    /// for charts and diagrams, keep their validated, bounded data rather than the argument envelope.
    pub(crate) fn retained(mut self, run: &ToolRun) -> Self {
        if self.builtin && self.name == "chart" {
            self.chart = mu_base::chart::parse(&self.args).ok().map(NativeChart::from);
        }
        if self.builtin && self.name == "diagram" {
            self.diagram = mu_base::diagram::parse(&self.args).ok().map(NativeDiagram::from);
        }
        if self.args.to_string().len() > INPUT_MAX {
            self.args = match self.name.as_str() {
                "bash" => serde_json::json!({"command": run.title, "async": self.args["async"] == true}),
                "edit" => serde_json::json!({"input": format!("@@:open {}", run.title)}),
                _ => serde_json::json!({"path": run.title}),
            };
        }
        self
    }

    fn barrier(&self) -> bool {
        self.name == "ask" || (self.name == "bash" && self.args["pty"].as_bool() == Some(true))
    }
}

impl ToolRun {
    pub(crate) fn start(id: String, call: &Call) -> Self {
        Self::new(id, call, CallState::Running)
    }

    pub(crate) fn preparing(id: String, call: &Call) -> Self {
        Self::new(id, call, CallState::Streaming)
    }

    fn new(id: String, call: &Call, state: CallState) -> Self {
        let kind = ToolKind::from_call(&call.name, call.builtin, &call.args);
        let block = Block::Call(LiveCall {
            id: id.clone(),
            name: call.name.clone(),
            args: call.args.clone(),
            builtin: call.builtin,
            kind,
            state,
            started: Instant::now(),
            live: LiveOutput::default(),
        });
        let mut run = Self {
            id,
            name: safe_line(&call.name),
            title: String::new(),
            input: input(&call.name, &call.args),
            detail: false,
            output: String::new(),
            status: ToolStatus::Running,
            label: String::new(),
            facts: String::new(),
            activity: String::new(),
            job: None,
            live_job: None,
            live_job_started_ms: None,
            warning: false,
            barrier: call.barrier(),
            rich: None,
            file: None,
            deferred: None,
            loaded_token: None,
        };
        run.present(&block);
        run
    }

    /// Takes the compact row from the shared presentation and returns its severity.
    fn present(&mut self, block: &Block) -> Severity {
        let Some(p) = present(block) else { return Severity::Ok };
        self.label = p.label;
        self.detail = p.detail || (p.running && !self.input.is_empty());
        self.title = one_line(&p.subject, TITLE_MAX);
        self.facts = one_line(&p.facts, FACTS_MAX);
        self.activity = activity(p.activity).to_owned();
        self.job = p.job;
        self.warning = p.severity == Severity::Warn;
        p.severity
    }

    /// The row's one-line text: what the call is, for accessibility and for search.
    pub(crate) fn line(&self) -> String {
        let label = if self.label.is_empty() { &self.name } else { &self.label };
        if self.title.is_empty() { label.clone() } else { format!("{label} {}", self.title) }
    }

    pub(crate) fn weight(&self) -> usize {
        self.id.len()
            + self.name.len()
            + self.title.len()
            + self.input.len()
            + self.output.len()
            + self.label.len()
            + self.facts.len()
            + self.activity.len()
            + self.job.as_ref().map_or(0, String::len)
            + self.rich.as_ref().map_or(0, RichResult::weight)
            + self.file.as_ref().map_or(0, String::len)
            + self.deferred.as_ref().map_or(0, String::len)
            + self.loaded_token.as_ref().map_or(0, String::len)
    }

    pub(crate) fn skipped(&mut self) {
        self.status = ToolStatus::Skipped;
        self.facts = "Skipped".into();
    }

    pub(crate) fn append(&mut self, chunk: &str) {
        let clean = strip(chunk);
        self.output.push_str(&clean);
        self.detail |= !clean.is_empty();
        if self.output.len() > OUTPUT_HEAD + OUTPUT_TAIL {
            self.output = fold(std::mem::take(&mut self.output));
        }
    }

    pub(crate) fn finish(&mut self, call: &Call, result: &ToolOutput) {
        let args = &call.args;
        let mut legacy;
        let result = if let Some(id) = legacy_background(call, result) {
            legacy = ToolOutput::ok("");
            legacy.meta = Some(mu_base::tool::ToolMeta::Bash(mu_base::tool::BashMeta {
                background: Some(id),
                ..Default::default()
            }));
            &legacy
        } else {
            result
        };
        let kind = ToolKind::from_call(&call.name, call.builtin, args).from_result(args, result);
        let blocks = kind.blocks(&call.name, args, result);
        let shown = body(&kind, result);
        let block = Block::Result { kind, blocks, images: Vec::new() };
        let severity = self.present(&block);
        let mut out = readable_output(&shown);
        if result.text.is_empty() && result.display.is_none() && result.meta.is_none() && !self.output.is_empty() {
            out = std::mem::take(&mut self.output);
            self.detail = true;
        }
        if call.name != "bash" {
            self.input.clear();
        }
        let images = result.images.len();
        if images > 0 {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[{images} image(s) not shown here]"));
        }
        let held = self.deferred.take();
        self.deferred = deferred_tool(result).map(str::to_owned);
        if self.deferred.is_some() {
            out.clear();
            self.detail = true;
        } else if held.is_some() {
            // The person unfolded the row to load this: a count-only presentation must not fold it away.
            self.detail |= !out.is_empty();
            self.loaded_token = held;
        }
        self.output = out;
        if call.builtin && call.name == "read" {
            self.detail |= !self.output.is_empty();
        }
        self.status = if result.is_error || severity != Severity::Ok { ToolStatus::Failed } else { ToolStatus::Done };
        self.rich = match (self.status, call.builtin, call.name.as_str()) {
            (ToolStatus::Done, true, "present") => result.presented().and_then(RichResult::presentation),
            (ToolStatus::Done, true, "chart") => call
                .chart
                .clone()
                .or_else(|| mu_base::chart::parse(args).ok().map(NativeChart::from))
                .map(|value| RichResult::Chart { value }),
            (ToolStatus::Done, true, "diagram") => call
                .diagram
                .clone()
                .or_else(|| mu_base::diagram::parse(args).ok().map(NativeDiagram::from))
                .map(|value| RichResult::Diagram { value }),
            _ => None,
        };
        self.file = match &result.meta {
            Some(mu_base::tool::ToolMeta::File(meta))
                if self.status == ToolStatus::Done
                    && !meta.path.is_empty()
                    && call.builtin
                    && matches!(call.name.as_str(), "read" | "write" | "edit") =>
            {
                Some(meta.path.clone())
            }
            _ => None,
        };
    }
}

fn activity(a: Activity) -> &'static str {
    match a {
        Activity::Read => "read",
        Activity::Search => "search",
        Activity::Change => "change",
        Activity::Command => "command",
        Activity::Delegate => "delegate",
        Activity::Wait => "wait",
        Activity::Status => "status",
        Activity::Other => "other",
    }
}

/// The job id of a background `bash` whose result has only the model's note.
fn legacy_background(call: &Call, result: &ToolOutput) -> Option<String> {
    if !call.builtin || call.name != "bash" || result.meta.is_some() || result.is_error {
        return None;
    }
    if call.args["async"] != true
        && !(call.args.is_null() && result.text.contains("\nWhen it finishes, mu automatically starts your next turn"))
    {
        return None;
    }
    let rest = result.text.trim_start().strip_prefix("Started background job ")?;
    let id = rest.split(|c: char| c.is_whitespace() || c == '.').next()?;
    (!id.is_empty()).then(|| safe_line(id))
}

/// What the call printed or said, without the notes mu adds for the model.
fn body(kind: &ToolKind, out: &ToolOutput) -> String {
    match kind {
        ToolKind::Bash { background: Some(_), recorded: true, .. } => String::new(),
        ToolKind::Bash { output, recorded: true, .. } => output.join("\n"),
        ToolKind::Task { text } | ToolKind::Other { text, .. } => text.clone(),
        ToolKind::Read { .. } | ToolKind::Write { .. } | ToolKind::Edit { .. } => {
            out.display.clone().unwrap_or_else(|| strip_file_tag(strip_model_notes(&out.text)).to_owned())
        }
        ToolKind::Bash { recorded: false, .. }
        | ToolKind::Grep { .. }
        | ToolKind::Glob { .. }
        | ToolKind::Todo { .. }
        | ToolKind::Ask { .. }
        | ToolKind::Chart(_)
        | ToolKind::Diagram(_)
        | ToolKind::Present
        | ToolKind::Review { .. } => out.display.clone().unwrap_or_else(|| strip_model_notes(&out.text).to_owned()),
    }
}

/// Text without terminal escape sequences, carriage-return redraws, or characters that hide or reorder text.
pub(crate) fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' || (n == '\u{1b}' && chars.peek() == Some(&'\\')) {
                            if n != '\u{7}' {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(c),
            c if hides(c) => {}
            c => out.push(c),
        }
    }
    out
}

fn fold(text: String) -> String {
    if text.len() <= OUTPUT_HEAD + OUTPUT_TAIL {
        return text;
    }
    let head = text.floor_char_boundary(OUTPUT_HEAD);
    let tail = text.ceil_char_boundary(text.len() - OUTPUT_TAIL);
    format!("{}\n… {} bytes omitted …\n{}", &text[..head], tail - head, &text[tail..])
}

fn readable_output(text: &str) -> String {
    let text = strip(text);
    let trimmed = text.trim();
    if trimmed.len() <= JSON_PARSE_MAX
        && (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
    {
        return fold(compact_json(&v));
    }
    fold(trimmed.trim_end().to_owned())
}

fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}… (+{} chars)", &s[..i], s[i..].chars().count()),
        None => s.to_owned(),
    }
}

fn one_line(s: &str, max: usize) -> String {
    let line: String = strip(s).split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => {
            let s = strip(s);
            if s.contains('\n') { format!("{:?}", clip(&s, STRING_MAX)) } else { clip(&s, STRING_MAX) }
        }
        other => other.to_string(),
    }
}

/// A value on one line: nested objects and arrays fold to a few keys, then a count.
fn inline(v: &Value, depth: usize) -> String {
    match v {
        Value::Object(m) if m.is_empty() => "{}".into(),
        Value::Array(a) if a.is_empty() => "[]".into(),
        Value::Object(m) if depth == 0 => format!("{{{} keys}}", m.len()),
        Value::Array(a) if depth == 0 => format!("[{} items]", a.len()),
        Value::Object(m) => {
            let shown: Vec<String> = m.iter().take(4).map(|(k, v)| format!("{k}: {}", inline(v, depth - 1))).collect();
            let more = if m.len() > 4 { format!(", … +{}", m.len() - 4) } else { String::new() };
            format!("{{{}{more}}}", shown.join(", "))
        }
        Value::Array(a) if depth <= 1 && a.iter().any(|v| v.is_object() || v.is_array()) => {
            format!("[{} items]", a.len())
        }
        Value::Array(a) => {
            let shown: Vec<String> = a.iter().take(3).map(|v| inline(v, depth - 1)).collect();
            let more = if a.len() > 3 { format!(", … +{} more", a.len() - 3) } else { String::new() };
            format!("[{}{more}]", shown.join(", "))
        }
        Value::String(_) => one_line(&scalar(v), 80),
        other => other.to_string(),
    }
}

/// JSON as `key: value` lines, nesting folded to one line each and long arrays to their first rows.
pub(crate) fn compact_json(v: &Value) -> String {
    match v {
        Value::Object(m) if !m.is_empty() => m
            .iter()
            .map(|(k, v)| match v {
                Value::String(_) => format!("{k}: {}", scalar(v)),
                other => format!("{k}: {}", inline(other, 2)),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Array(a) if !a.is_empty() => {
            let mut lines = vec![format!("{} items", a.len())];
            lines.extend(a.iter().take(8).map(|v| format!("- {}", inline(v, 2))));
            if a.len() > 8 {
                lines.push(format!("… {} more", a.len() - 8));
            }
            lines.join("\n")
        }
        other => scalar(other),
    }
}

fn text_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| args.get(k).and_then(Value::as_str)).filter(|s| !s.trim().is_empty())
}

fn input(name: &str, args: &Value) -> String {
    if name == "bash"
        && let Some(cmd) = text_arg(args, &["command", "cmd"])
    {
        return clip_bytes(strip(cmd).trim(), INPUT_MAX);
    }
    if name == "write"
        && let Some(content) = args["content"].as_str()
    {
        return clip_bytes(&strip(content), INPUT_MAX);
    }
    String::new()
}

fn clip_bytes(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let at = s.floor_char_boundary(max);
    format!("{}… (+{} bytes)", &s[..at], s.len() - at)
}

#[cfg(test)]
mod tests {
    use mu_base::tool::{BashMeta, ToolMeta};
    use serde_json::json;

    use super::*;

    const NEXT_TURN: &str =
        "When it finishes, mu automatically starts your next turn with its result; use `wait` when you need it now.";

    fn call(name: &str, args: Value) -> Call {
        Call::new(name.into(), true, args)
    }

    fn run(name: &str, args: Value, out: ToolOutput) -> ToolRun {
        let call = call(name, args);
        let mut run = ToolRun::start("1".into(), &call);
        run.finish(&call, &out);
        run
    }

    fn bash_meta(output_end: usize) -> BashMeta {
        BashMeta { output_end, ..Default::default() }
    }

    #[test]
    fn full_chart_data_waits_for_a_successful_result() {
        let points: Vec<_> = (0..2000).map(|i| (i, f64::from(i) * 0.25)).collect();
        let chart = call("chart", json!({"kind":"line", "series":[{"points":points}]}));
        assert!(chart.args.to_string().len() > INPUT_MAX);
        let mut run = ToolRun::start("large".into(), &chart);
        assert!(run.rich.is_none());
        let chart = chart.retained(&run);
        run.finish(&chart, &ToolOutput::err("failed"));
        assert!(run.rich.is_none());
        run.finish(&chart, &ToolOutput::ok("shown"));
        let Some(RichResult::Chart { value }) = run.rich else { panic!("chart was lost") };
        assert_eq!(value.series[0].points.len(), points.len());
    }

    #[test]
    fn full_diagram_data_waits_for_a_successful_result() {
        let mut source = String::from("flowchart TD\n");
        for i in 0..600 {
            source.push_str(&format!("  N{i}[Node {i}] --> N{}[Node {}]\n", i + 1, i + 1));
        }
        let diagram = call("diagram", json!({"title": "Flow", "source": source}));
        assert!(diagram.args.to_string().len() > INPUT_MAX);
        let mut run = ToolRun::start("large-diagram".into(), &diagram);
        assert!(run.rich.is_none());
        let diagram = diagram.retained(&run);
        run.finish(&diagram, &ToolOutput::err("failed"));
        assert!(run.rich.is_none());
        run.finish(&diagram, &ToolOutput::ok("shown"));
        let Some(RichResult::Diagram { value }) = run.rich else { panic!("diagram was lost") };
        assert_eq!(value.source, source.trim());
    }

    #[test]
    fn a_background_command_shows_its_job_and_no_instructions_for_the_model() {
        let text = format!("Started background job bg_8.\n{NEXT_TURN}");
        let mut typed = ToolOutput::ok(text.clone());
        typed.meta = Some(ToolMeta::Bash(BashMeta { background: Some("bg_8".into()), ..bash_meta(0) }));
        // A session written before the metadata existed has only the text.
        for out in [typed, ToolOutput::ok(text)] {
            let r = run("bash", json!({"command": "cargo test", "async": true}), out);
            assert_eq!((r.label.as_str(), r.title.as_str(), r.activity.as_str()), ("Started", "cargo test", "command"));
            assert_eq!(r.job.as_deref(), Some("bg_8"));
            assert!(r.output.is_empty(), "{}", r.output);
            assert!(!r.facts.contains("next turn") && !r.line().contains("next turn"));
            assert_eq!(r.status, ToolStatus::Done);
        }
    }

    #[test]
    fn an_end_only_launch_is_not_command_output_but_identical_foreground_text_is() {
        let text = format!("Started background job bg_8.\n{NEXT_TURN}");
        let r = run("bash", Value::Null, ToolOutput::ok(&text));
        assert_eq!(r.job.as_deref(), Some("bg_8"));
        assert!(r.output.is_empty());
        let r = run("bash", json!({"command":"cat log"}), ToolOutput::ok(&text));
        assert_eq!(r.output, text);
    }

    #[test]
    fn a_read_with_output_has_a_disclosure_but_an_empty_read_does_not() {
        let args = json!({"path":"main.rs"});
        let r = run("read", args.clone(), ToolOutput::ok("[main.rs#AB12]\n1:fn main() {}"));
        assert!(r.detail);
        assert_eq!(r.facts, "1 line");
        assert_eq!(r.output, "1:fn main() {}");
        let r = run("read", args, ToolOutput::ok(""));
        assert!(!r.detail);
        assert!(r.output.is_empty());
    }

    #[test]
    fn a_legacy_async_task_has_no_launch_note() {
        let text = format!("Started 1 background job(s): Drive (task)\n{NEXT_TURN}");
        let r = run("task", json!({"tasks": [{"name": "Drive"}], "async": true}), ToolOutput::ok(text));
        assert_eq!((r.activity.as_str(), r.title.as_str()), ("delegate", "Drive"));
        assert!(r.output.is_empty(), "{}", r.output);
    }

    #[test]
    fn a_live_command_is_a_running_row_with_the_whole_command_as_input() {
        let args = json!({"command": "cd app\ncargo test -q"});
        let r = ToolRun::start("1".into(), &call("bash", args));
        assert_eq!((r.label.as_str(), r.title.as_str(), r.facts.as_str()), ("Run", "cd app", "Running"));
        assert_eq!((r.input.as_str(), r.line().as_str()), ("cd app\ncargo test -q", "Run cd app"));
        assert_eq!(
            (r.activity.as_str(), r.status, r.warning, r.barrier),
            ("command", ToolStatus::Running, false, false)
        );
    }

    #[test]
    fn ask_and_terminal_calls_are_barriers() {
        assert!(ToolRun::start("1".into(), &call("ask", json!({"questions": []}))).barrier);
        assert!(ToolRun::start("2".into(), &call("bash", json!({"command": "vim", "pty": true}))).barrier);
        assert!(!ToolRun::start("3".into(), &call("bash", json!({"command": "ls"}))).barrier);
    }

    #[test]
    fn a_non_zero_exit_is_a_warning_with_the_commands_own_output() {
        let mut out = ToolOutput::err("boom\nexit 4");
        out.meta =
            Some(ToolMeta::Bash(BashMeta { exit_code: Some(4), wall_secs: Some(1.7), ..bash_meta("boom".len()) }));
        let r = run("bash", json!({"command": "make check\nprintf done"}), out);
        assert_eq!((r.label.as_str(), r.title.as_str()), ("Ran", "make check"));
        assert_eq!(r.facts, "Failed · 1.7s · Exit 4");
        assert_eq!(r.output, "boom");
        assert!(r.warning);
        assert_eq!(r.status, ToolStatus::Failed);
    }

    #[test]
    fn a_tool_error_is_not_a_warning() {
        let r = run("read", json!({"path": "missing.rs"}), ToolOutput::err("not found"));
        assert_eq!((r.activity.as_str(), r.title.as_str(), r.output.as_str()), ("read", "missing.rs", "not found"));
        assert!(!r.warning);
        assert_eq!(r.status, ToolStatus::Failed);
    }

    #[test]
    fn an_unknown_tool_has_a_safe_name_and_never_shows_its_raw_arguments() {
        let name = "ext\u{202e}_query\nnever a second row";
        let r = ToolRun::start("1".into(), &call(name, json!({"payload": "do not summarise raw args"})));
        assert_eq!((r.name.as_str(), r.label.as_str(), r.activity.as_str()), ("ext_query", "ext_query", "other"));
        assert!(!r.title.contains("payload"), "{}", r.title);
    }

    #[test]
    fn an_edit_is_named_by_its_file_not_its_syntax_and_shows_its_diff() {
        let args = json!({"input": "@@:open main.rs\nchange"});
        let r = run("edit", args.clone(), ToolOutput::ok("Edited").with_display("-1|old\n+1|new\n+2|extra"));
        assert_eq!((r.label.as_str(), r.title.as_str(), r.facts.as_str()), ("Edit", "main.rs", "+2 −1"));
        assert_eq!(r.output, "-1|old\n+1|new\n+2|extra");
        assert!(r.detail && r.input.is_empty());
        let live = ToolRun::start("1".into(), &call("edit", args.clone()));
        assert_eq!(live.title, "main.rs");
        assert!(!live.line().contains("@@:open"));
        // Without a diff, the file's hash tag line is the model's, not the person's.
        let r = run("edit", args, ToolOutput::ok("[main.rs#AB12]\nEdited"));
        assert_eq!(r.output, "Edited");
    }

    #[test]
    fn notes_for_the_model_are_dropped_from_results_and_errors() {
        for name in ["read", "grep", "task", "job_send"] {
            let out = ToolOutput::err(NEXT_TURN).with_display("Request failed");
            assert_eq!(run(name, json!({}), out).output, "Request failed");
            let hidden = ToolOutput::ok(NEXT_TURN).with_display("");
            assert!(run(name, json!({}), hidden).output.is_empty());
        }
        let notes = format!(
            "\n\n<background-jobs>\nbg_1 (bash: cargo test) has been running for 10s.\n{NEXT_TURN}\n</background-jobs>"
        );
        let r = run("grep", json!({"pattern": "x"}), ToolOutput::ok(format!("a.rs:1: x{notes}")));
        assert_eq!(r.output, "a.rs:1: x");
        let r = run("grep", json!({"pattern": "x"}), ToolOutput::err(format!("bad pattern{notes}")));
        assert_eq!((r.output.as_str(), r.status), ("bad pattern", ToolStatus::Failed));
        let path = "[mu: the relative path `a.rs` was resolved against the session directory /a, but the bash shell is in /b. If you meant the shell's directory, repeat the call with an absolute path.]";
        let r = run("read", json!({"path": "a.rs"}), ToolOutput::ok(format!("hdr\nline\n\n{path}")));
        assert_eq!(r.output, "hdr\nline");
    }

    #[test]
    fn json_output_becomes_short_lines() {
        let big: Vec<Value> =
            (0..30).map(|i| json!({"id": i, "name": format!("n{i}"), "tags": ["a", "b", "c", "d"]})).collect();
        let text = serde_json::to_string(&json!({"ok": true, "items": big, "note": "hello"})).unwrap();
        let out = readable_output(&text);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "ok: true");
        assert!(lines[1].starts_with("items: [{id: 0, name: n0, tags: [4 items]}"), "{}", lines[1]);
        assert_eq!(lines[2], "note: hello");
        assert!(out.len() < text.len() / 2);
        let list = readable_output(&serde_json::to_string(&json!([1, 2, 3])).unwrap());
        assert_eq!(list, "3 items\n- 1\n- 2\n- 3");
    }

    #[test]
    fn escapes_and_hidden_characters_never_reach_the_screen() {
        assert_eq!(strip("\u{1b}[31mred\u{1b}[0m \u{202e}x\u{1b}]0;title\u{7}y"), "red xy");
        assert_eq!(strip("a\r\nb\rc"), "a\nb\nc");
    }

    #[test]
    fn long_output_keeps_its_start_and_its_end() {
        let text: String = (0..20000).map(|i| format!("line {i}\n")).collect();
        let mut out = ToolOutput::ok(text.clone());
        out.meta = Some(ToolMeta::Bash(bash_meta(text.len())));
        let r = run("bash", json!({"command": "x"}), out);
        assert!(r.output.starts_with("line 0\n"));
        assert!(r.output.ends_with("line 19999"));
        assert!(r.output.contains("bytes omitted"));
        assert!(r.output.len() <= OUTPUT_HEAD + OUTPUT_TAIL + 64);
        assert_eq!(r.status, ToolStatus::Done);
    }

    #[test]
    fn streamed_output_is_kept_when_the_result_is_empty_and_failures_say_so() {
        let call = call("bash", json!({"command": "x"}));
        let mut r = ToolRun::start("1".into(), &call);
        r.append("\u{1b}[32mok\u{1b}[0m\npart");
        assert_eq!(r.output, "ok\npart");
        r.finish(&call, &ToolOutput::err(""));
        assert_eq!(r.output, "ok\npart");
        assert_eq!(r.status, ToolStatus::Failed);
    }

    #[test]
    fn only_a_finished_file_tool_offers_its_file() {
        let done = |name: &str, out: ToolOutput| {
            let mut out = out;
            out.meta = Some(ToolMeta::File(mu_base::tool::FileMeta { path: "src/a.rs".into(), ..Default::default() }));
            run(name, json!({"path": "src/a.rs:1-9"}), out).file
        };
        assert_eq!(done("read", ToolOutput::ok("1:x")).as_deref(), Some("src/a.rs"));
        assert_eq!(done("edit", ToolOutput::ok("-1|a\n+1|b")).as_deref(), Some("src/a.rs"));
        assert_eq!(done("read", ToolOutput::err("no such file")), None);
        assert_eq!(done("grep", ToolOutput::ok("x")), None);
    }

    #[test]
    fn a_loaded_search_stays_unfoldable_though_a_live_one_has_only_its_count() {
        for name in ["grep", "glob"] {
            let args = json!({"pattern": "x"});
            assert!(!run(name, args.clone(), ToolOutput::ok("a.rs:1: x")).detail);

            let mut events = vec![mu_base::events::AgentEvent::ToolEnd {
                id: "1".into(),
                name: name.into(),
                output: ToolOutput::ok("a.rs:1: x"),
            }];
            mu_base::wire::compact_tools(&mut events, |_, _| "snapshot:t1".into());
            let Some(mu_base::events::AgentEvent::ToolEnd { output: stub, .. }) = events.pop() else { unreachable!() };
            let mut held = run(name, args.clone(), stub);
            assert!(held.detail && held.output.is_empty() && held.loaded_token.is_none());
            held.finish(&call(name, args), &ToolOutput::ok("a.rs:1: x"));
            assert!(held.detail);
            assert_eq!((held.output.as_str(), held.deferred), ("a.rs:1: x", None));
            assert_eq!(held.loaded_token.as_deref(), Some("snapshot:t1"));
        }
    }

    #[test]
    fn a_skipped_call_says_so() {
        let mut r = ToolRun::start("1".into(), &call("bash", json!({"command": "x"})));
        r.skipped();
        assert_eq!((r.status, r.facts.as_str()), (ToolStatus::Skipped, "Skipped"));
    }
}
