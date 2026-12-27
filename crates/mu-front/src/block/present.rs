//! Compact transcript rows projected from retained tool and job blocks. Expansion uses the original blocks.

use crate::text::diffview;
use crate::units::{format_size, format_span};
use mu_base::events::{JobKind, SubagentState};
use mu_base::tool::ToolMeta;
use serde_json::Value;
use std::time::Duration;

use super::parts::{Fact, summary};
use super::{Block, CallState, Counted, DiffKind, JobBlock, Tone, ToolBlock, ToolKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Activity {
    Read,
    Search,
    Change,
    Command,
    Delegate,
    Wait,
    Status,
    Other,
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Severity {
    #[default]
    Ok,
    /// Non-zero command exit or partial failure in a group.
    Warn,
    /// Hard tool/system error, failed subagent, or every call in a group failed.
    Error,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Presentation {
    pub activity: Activity,
    pub label: String,
    pub subject: String,
    pub facts: String,
    pub failed: bool,
    pub severity: Severity,
    pub running: bool,
    pub detail: bool,
    /// A single known job identity, not display text or a parent call ID.
    pub job: Option<String>,
}

/// Live calls have no retained elapsed sample. Do not read the clock or use current job state to
/// embellish a historical call; status and wait reports are kept as detail, not parsed for facts.
pub fn present(block: &Block) -> Option<Presentation> {
    let mut row = match block {
        Block::Call(call) => {
            let mut row = Row::for_kind(&call.kind, Some(&call.args), call.builtin, false);
            let status = match call.state {
                CallState::Streaming => "Preparing",
                CallState::Running => "Running",
            };
            row.active(status);
            row.detail |= !call.live.lines.is_empty() || !call.live.partial.is_empty();
            row
        }
        Block::Result { kind, blocks, .. } => {
            let args = blocks.iter().find_map(|block| match block {
                ToolBlock::Header { args, .. } => Some(args),
                _ => None,
            });
            let mut row = Row::for_kind(kind, args, true, true);
            for block in blocks {
                row.tool(block);
            }
            row
        }
        Block::Tool(tool) => {
            let mut row = match tool {
                ToolBlock::Header { name, args, meta, .. } => {
                    Row::named(name, Some(args), &summary(name, args, meta.as_ref()), true, true)
                }
                ToolBlock::Streaming { name, args } | ToolBlock::Running { name, args, .. } => {
                    Row::named(name, Some(args), &summary(name, args, None), true, false)
                }
                ToolBlock::Read { .. } | ToolBlock::Image { .. } => Row::new(Activity::Read, "Read", ""),
                ToolBlock::Count { .. } => Row::new(Activity::Search, "Search", ""),
                ToolBlock::Plan { .. } => Row::new(Activity::Change, "Write", ""),
                ToolBlock::Review { .. } => Row::new(Activity::Other, "Review", ""),
                ToolBlock::Ask { .. } => Row::new(Activity::Other, "Ask", ""),
                ToolBlock::Chart(_) => Row::new(Activity::Other, "Chart", ""),
                ToolBlock::Diagram(_) => Row::new(Activity::Other, "Diagram", ""),
                ToolBlock::Presented(_) => Row::new(Activity::Other, "Present", ""),
                ToolBlock::Todo { .. } => Row::new(Activity::Other, "Todo", ""),
                _ => Row::new(Activity::Other, "Tool", ""),
            };
            row.tool(tool);
            row
        }
        Block::Job(job) => Row::for_job(job)?,
        _ => return None,
    };
    if let Some(reason) = row.diagnostic.take() {
        row.facts.push(reason);
    }
    let state = row.status.or(row.failed.then_some("Failed"));
    let facts = state.into_iter().map(str::to_string).chain(row.facts).collect::<Vec<_>>().join(" · ");
    Some(Presentation {
        activity: row.activity,
        label: row.label,
        subject: row.subject,
        facts,
        failed: row.failed,
        severity: row.severity,
        running: row.running,
        detail: row.detail,
        job: row.job,
    })
}

struct Row {
    activity: Activity,
    label: String,
    subject: String,
    status: Option<&'static str>,
    facts: Vec<String>,
    diagnostic: Option<String>,
    failed: bool,
    severity: Severity,
    running: bool,
    detail: bool,
    job: Option<String>,
}

impl Row {
    fn new(activity: Activity, label: &str, subject: &str) -> Self {
        Self {
            activity,
            label: one_line(label),
            subject: one_line(subject),
            status: None,
            facts: Vec::new(),
            diagnostic: None,
            failed: false,
            severity: Severity::Ok,
            running: false,
            detail: false,
            job: None,
        }
    }

    fn warn(&mut self) {
        self.failed = true;
        self.severity = self.severity.max(Severity::Warn);
    }

    fn error(&mut self) {
        self.failed = true;
        self.severity = Severity::Error;
    }

    fn for_kind(kind: &ToolKind, args: Option<&Value>, builtin: bool, finished: bool) -> Self {
        use Activity::*;
        match kind {
            ToolKind::Read { path, .. } => Self::new(Read, "Read", path),
            ToolKind::Grep { pattern, .. } => Self::new(Search, "Grep", pattern),
            ToolKind::Glob { pattern, .. } => Self::new(Search, "Glob", pattern),
            ToolKind::Write { path, .. } => Self::new(Change, "Write", path),
            ToolKind::Edit { path, .. } => Self::new(Change, "Edit", path),
            ToolKind::Bash { command, .. } => Self::command(command, finished),
            ToolKind::Task { .. } => Self::task(args),
            ToolKind::Todo { .. } => Self::new(Other, "Todo", ""),
            ToolKind::Ask { .. } => Self::new(Other, "Ask", ""),
            ToolKind::Chart(chart) => Self::new(Other, "Chart", chart.title.as_deref().unwrap_or("")),
            ToolKind::Diagram(diagram) => {
                Self::new(Other, "Diagram", diagram.title.as_deref().unwrap_or(&diagram.kind))
            }
            ToolKind::Present => Self::new(Other, "Present", ""),
            ToolKind::Review { .. } => Self::new(Other, "Review", arg(args, "scope")),
            ToolKind::Other { name, target, .. } => match name.as_str() {
                // These operations have no dedicated result kind. A retained Other result does
                // not distinguish a built-in from a plugin with the same name.
                "bash" | "wait" | "job_status" | "job_send" | "job_cancel" | "web_search" => {
                    Self::named(name, args, target, builtin, finished)
                }
                _ => Self::other(name, target),
            },
        }
    }

    fn named(name: &str, args: Option<&Value>, target: &str, builtin: bool, finished: bool) -> Self {
        use Activity::*;
        if !builtin {
            return Self::other(name, target);
        }
        match name {
            "read" => Self::new(Read, "Read", target),
            "grep" => Self::new(Search, "Grep", arg_or(args, "pattern", target)),
            "glob" => Self::new(Search, "Glob", arg_or(args, "pattern", target)),
            "edit" => Self::new(Change, "Edit", target),
            "write" => Self::new(Change, "Write", target),
            "bash" => Self::command(arg_or(args, "command", target), finished),
            "task" => Self::task(args),
            "wait" => {
                let mut row = Self::new(Wait, "Wait", target);
                match args.and_then(|args| args["ids"].as_array()).map(Vec::as_slice) {
                    Some([Value::String(id)]) if has_text(id) => {
                        row.subject = one_line(id);
                        row.link(id);
                    }
                    Some(ids) if !ids.is_empty() => {
                        let names: Vec<_> = ids.iter().filter_map(Value::as_str).map(one_line).collect();
                        row.subject = names.join(", ");
                    }
                    _ if args.is_some_and(|args| args["all"].as_bool() == Some(true)) => {
                        row.subject = "all".into();
                    }
                    _ => {}
                }
                row
            }
            "job_status" | "job_send" | "job_cancel" => {
                let (activity, label) = match name {
                    "job_status" => (Status, "Status"),
                    "job_send" => (Other, "Send"),
                    _ => (Other, "Cancel"),
                };
                let mut row = Self::new(activity, label, target);
                if name != "job_cancel" || !args.is_some_and(|args| args["all"].as_bool() == Some(true)) {
                    row.link(arg(args, "id"));
                }
                row
            }
            "web_search" => Self::new(Search, "Web search", arg_or(args, "query", target)),
            _ => Self::other(name, target),
        }
    }

    fn other(name: &str, target: &str) -> Self {
        let mut row = Self::new(Activity::Other, name, target);
        if row.label.is_empty() {
            row.label = "Tool".into();
        }
        row
    }

    fn task(args: Option<&Value>) -> Self {
        let Some(tasks) = args.and_then(|args| args["tasks"].as_array()).filter(|tasks| !tasks.is_empty()) else {
            return Self::new(Activity::Delegate, "Subagent", "");
        };
        if let [task] = tasks.as_slice() {
            // A requested name need not be the assigned job ID. Use the job row's identity to link.
            let subject = arg_or(Some(task), "name", arg(Some(task), "resume"));
            return Self::new(Activity::Delegate, "Subagent", subject);
        }
        Self::new(Activity::Delegate, "Subagents", &tasks.len().to_string())
    }

    fn command(command: &str, finished: bool) -> Self {
        let mut row = Self::new(Activity::Command, if finished { "Ran" } else { "Run" }, command);
        row.detail = !command.trim().is_empty();
        row
    }

    fn for_job(job: &JobBlock) -> Option<Self> {
        match job {
            JobBlock::Row { name, state, kind, secs, result_line, .. } => {
                let (activity, label) = match kind {
                    JobKind::Subagent => (Activity::Delegate, "Subagent"),
                    JobKind::Bash => (Activity::Command, "Command"),
                };
                let mut row = Self::new(activity, label, name);
                row.link(name);
                match state {
                    SubagentState::Queued => row.active("Queued"),
                    SubagentState::Running => row.active("Running"),
                    SubagentState::Done => row.status = Some("Done"),
                    SubagentState::Failed => {
                        if *kind == JobKind::Bash {
                            row.warn();
                        } else {
                            row.error();
                        }
                    }
                }
                if *state != SubagentState::Queued {
                    row.elapsed(*secs);
                }
                row.detail = true; // The activity card always shows state and usage.
                if row.failed {
                    row.diagnostic = result_line.as_deref().map(one_line).filter(|s| !s.is_empty());
                }
                Some(row)
            }
            JobBlock::BashResult { command, output, tone, facts } => {
                let mut row = Self::command(command, true);
                row.command_result(output, *tone, facts);
                Some(row)
            }
            // Detail rows have no identity of their own; the caller attaches their source to a job.
            JobBlock::Details { .. } => None,
        }
    }

    fn tool(&mut self, block: &ToolBlock) {
        match block {
            ToolBlock::Header { failed, meta, .. } => {
                if *failed {
                    self.error();
                }
                if let Some(ToolMeta::File(file)) = meta
                    && !file.path.is_empty()
                {
                    self.subject = one_line(&file.path);
                }
            }
            ToolBlock::Bash { command, output, tone, facts, .. } => {
                self.activity = Activity::Command;
                self.label = "Ran".into();
                self.subject = one_line(command);
                self.detail |= has_text(command);
                self.command_result(output, *tone, facts);
            }
            ToolBlock::BashBackground { id } => {
                self.activity = Activity::Command;
                self.label = "Started".into();
                self.link(id);
                let name = one_line(id);
                if self.subject.is_empty() {
                    self.subject = name;
                } else if !name.is_empty() {
                    self.facts.push(name);
                }
            }
            ToolBlock::Diff { path, diff, kind, .. } => {
                self.activity = Activity::Change;
                self.label = match kind {
                    DiffKind::Edit => "Edit",
                    DiffKind::Write => "Write",
                }
                .into();
                self.subject = one_line(path);
                if has_text(diff) {
                    self.detail = true;
                    let (adds, dels) = diffview::counts(diff);
                    if adds != 0 || dels != 0 {
                        self.facts.push(format!("+{adds} −{dels}"));
                    }
                }
            }
            ToolBlock::Plan { lines } | ToolBlock::Read { lines } => self.count(*lines, "line", "lines"),
            ToolBlock::Image { bytes, .. } => self.facts.push(format_size(*bytes)),
            ToolBlock::Count { what, n } => match what {
                Counted::Matches => self.count(*n, "match", "matches"),
                Counted::Files => self.count(*n, "file", "files"),
            },
            ToolBlock::Review { md, needs_fixes } => {
                self.detail |= has_text(md);
                self.facts.push(if *needs_fixes { "Needs fixes" } else { "Passed" }.into());
            }
            ToolBlock::Ask { questions, answers } => {
                self.detail |= !questions.is_empty() || answers.iter().flatten().any(|a| has_text(a));
            }
            ToolBlock::Chart(chart) => {
                if let Some(title) = &chart.title {
                    self.subject = one_line(title);
                }
            }
            ToolBlock::Diagram(diagram) => {
                if let Some(title) = &diagram.title {
                    self.subject = one_line(title);
                }
            }
            ToolBlock::Presented(record) => {
                self.detail = record.items.iter().any(|item| item.kind == mu_base::present::ItemKind::Report);
            }
            ToolBlock::Todo { phases } => self.detail |= phases.iter().any(|phase| !phase.tasks.is_empty()),
            ToolBlock::Text { text, .. } => self.detail |= has_text(text),
            ToolBlock::Error { text } => {
                self.error();
                self.detail |= has_text(text);
                if self.diagnostic.is_none() {
                    self.diagnostic = Some(one_line(text)).filter(|s| !s.is_empty());
                }
            }
            ToolBlock::Streaming { .. } => self.active("Preparing"),
            ToolBlock::Running { tail, elapsed, .. } => {
                self.active("Running");
                self.elapsed(*elapsed as f64);
                self.detail |= !tail.is_empty();
            }
            ToolBlock::Pty { args, rows, elapsed, waiting, .. } => {
                self.activity = Activity::Command;
                self.label = "Run".into();
                self.subject = one_line(arg(Some(args), "command"));
                self.active(if *waiting { "Waiting for input" } else { "Running" });
                self.elapsed(*elapsed as f64);
                self.detail |= !rows.is_empty() || !self.subject.is_empty();
            }
        }
    }

    fn command_result(&mut self, output: &[String], tone: Tone, facts: &[Fact]) {
        self.detail |= !output.is_empty();
        match tone {
            Tone::Pending => self.active("Running"),
            Tone::Error => self.warn(),
            Tone::Success => {}
        }
        for fact in facts {
            match fact {
                Fact::Wall(secs) => self.elapsed(*secs),
                Fact::Exit(code) if *code != 0 => {
                    self.warn();
                    self.facts.push(format!("Exit {code}"));
                }
                Fact::TimedOut => {
                    self.error();
                    self.status = Some("Timed out");
                }
                Fact::Cancelled => self.status = Some("Cancelled"),
                Fact::Running(secs) => {
                    self.active("Running");
                    self.elapsed(*secs as f64);
                }
                Fact::Lines(lines) => self.count(*lines, "line", "lines"),
                Fact::Artifact(_) => self.detail = true,
                Fact::Note(note) => self.detail |= has_text(note),
                Fact::Exit(_) | Fact::Timeout(_) | Fact::KillHint => {}
            }
        }
    }

    fn active(&mut self, status: &'static str) {
        self.running = true;
        self.status = Some(status);
    }

    fn link(&mut self, id: &str) {
        if !id.trim().is_empty() {
            self.job = Some(id.to_string());
        }
    }

    fn elapsed(&mut self, secs: f64) {
        if (0.0..60.0).contains(&secs) && secs.fract() != 0.0 {
            self.facts.push(format!("{secs:.1}s"));
        } else if (0.0..u64::MAX as f64).contains(&secs) {
            self.facts.push(format_span(Duration::from_secs(secs as u64)));
        }
    }

    fn count(&mut self, n: usize, one: &str, many: &str) {
        self.facts.push(format!("{n} {}", if n == 1 { one } else { many }));
    }
}

fn arg<'a>(args: Option<&'a Value>, key: &str) -> &'a str {
    args.and_then(|args| args[key].as_str()).unwrap_or("")
}

fn arg_or<'a>(args: Option<&'a Value>, key: &str, fallback: &'a str) -> &'a str {
    let value = arg(args, key);
    if value.trim().is_empty() { fallback } else { value }
}

fn has_text(text: &str) -> bool {
    !text.trim().is_empty()
}

/// Use the retained (already output-redacted) text in all compact surfaces; never expand raw
/// argument objects into summaries. Strip controls that can escape or reorder the compact line.
pub fn one_line(text: &str) -> String {
    text.trim()
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(
            |&c| !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'),
        )
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{Call, LiveOutput};
    use mu_base::tool::{BashMeta, FileMeta, SearchMeta, ToolOutput};
    use serde_json::json;
    use std::time::Instant;

    fn result(name: &str, args: Value, output: ToolOutput) -> Block {
        let kind = ToolKind::from_call(name, true, &args).from_result(&args, &output);
        let blocks = kind.blocks(name, &args, &output);
        Block::Result { kind, blocks, images: Vec::new() }
    }

    #[test]
    fn counts_are_facts_not_disclosures() {
        let mut output = ToolOutput::ok("not retained as a preview");
        output.meta =
            Some(ToolMeta::File(FileMeta { path: "resolved.rs".into(), lines: Some(1), ..Default::default() }));
        let row = present(&result("read", json!({"path": "link.rs"}), output)).unwrap();
        assert_eq!((row.activity, row.subject.as_str(), row.facts.as_str()), (Activity::Read, "resolved.rs", "1 line"));
        assert!(!row.detail);

        for (tool, what, n, expected) in [("grep", "matches", 1, "1 match"), ("glob", "files", 2, "2 files")] {
            let mut output = ToolOutput::ok("not retained as a preview");
            output.meta = Some(ToolMeta::Search(SearchMeta { what: what.into(), n }));
            let row = present(&result(tool, json!({"pattern": "*.rs"}), output)).unwrap();
            assert_eq!((row.activity, row.subject.as_str(), row.facts.as_str()), (Activity::Search, "*.rs", expected));
            assert!(!row.detail);
        }
    }

    #[test]
    fn a_retained_diff_contributes_changes_and_detail() {
        let output = ToolOutput::ok("Edited").with_display("-1|old\n+1|new\n+2|extra");
        let row = present(&result("edit", json!({"input": "@@:open main.rs\nchange"}), output)).unwrap();
        assert_eq!((row.activity, row.subject.as_str(), row.facts.as_str()), (Activity::Change, "main.rs", "+2 −1"));
        assert!(row.detail);
    }

    #[test]
    fn shell_facts_are_independent_of_command_output() {
        let mut output = ToolOutput::ok("timed out\nnot an exit code");
        output.meta = Some(ToolMeta::Bash(BashMeta {
            output_end: output.text.len(),
            wall_secs: Some(1.7),
            exit_code: Some(4),
            ..Default::default()
        }));
        let row = present(&result("bash", json!({"command":"make check\nprintf done"}), output)).unwrap();
        assert_eq!((row.activity, row.label.as_str(), row.subject.as_str()), (Activity::Command, "Ran", "make check"));
        assert_eq!(row.facts, "Failed · 1.7s · Exit 4");
        assert!(row.failed && row.detail && !row.running);
    }

    #[test]
    fn only_a_single_explicit_job_is_linked_and_reports_stay_historical() {
        let output = || ToolOutput::ok("Timed out after 5s; still running: Drive.");
        let row = present(&result("wait", json!({"ids":["Drive"], "timeout":5}), output())).unwrap();
        assert_eq!((row.activity, row.job.as_deref()), (Activity::Wait, Some("Drive")));
        assert!(row.detail && !row.failed && !row.running);
        assert!(row.facts.is_empty());

        let row = present(&result("wait", json!({"ids":["Drive", "Inspect"]}), output())).unwrap();
        assert_eq!((row.subject.as_str(), row.job), ("Drive, Inspect", None));
        let row = present(&result("job_status", json!({"id":"Drive"}), output())).unwrap();
        assert_eq!((row.activity, row.job.as_deref()), (Activity::Status, Some("Drive")));
        assert!(!row.running);
        let row = present(&result("task", json!({"tasks":[{"name":"Drive"}]}), output())).unwrap();
        assert_eq!((row.activity, row.subject.as_str(), row.job), (Activity::Delegate, "Drive", None));

        let job = Block::Job(JobBlock::Row {
            name: "Drive".into(),
            state: SubagentState::Running,
            kind: JobKind::Subagent,
            secs: 1100.0,
            model: None,
            tools: 1,
            cost: crate::block::CostState::Unknown,
            tokens: None,
            context: None,
            last: "Reading tests".into(),
            call: Some("call-1".into()),
            result_line: None,
        });
        let row = present(&job).unwrap();
        assert_eq!(row.job.as_deref(), Some("Drive"));
        assert_eq!(row.facts, "Running · 18m 20s");
        assert!(row.running && row.detail && !row.failed);
    }

    #[test]
    fn an_unknown_tool_has_a_safe_name_and_only_discloses_retained_detail() {
        let name = "ext\u{202e}_query\nnever a second row";
        let row = present(&result(name, json!({"payload":"do not summarise raw args"}), ToolOutput::ok(""))).unwrap();
        assert_eq!((row.activity, row.label.as_str(), row.subject.as_str()), (Activity::Other, "ext_query", ""));
        assert!(!row.detail);

        let row = present(&result(name, json!({}), ToolOutput::err("no access\nexpanded diagnostic"))).unwrap();
        assert_eq!(row.facts, "Failed · no access");
        assert!(row.failed && row.detail);
    }

    #[test]
    fn non_zero_bash_exit_is_warn_while_tool_error_is_error() {
        let mut bash_out = ToolOutput::err("diff found");
        bash_out.meta = Some(ToolMeta::Bash(BashMeta {
            output_end: bash_out.text.len(),
            exit_code: Some(1),
            ..Default::default()
        }));
        let bash_row = present(&result("bash", json!({"command":"git diff --check"}), bash_out)).unwrap();
        assert!(bash_row.failed);
        assert_eq!(bash_row.severity, Severity::Warn, "non-zero bash exit should be Warn, not Error");

        let err_row = present(&result("read", json!({"path":"missing.rs"}), ToolOutput::err("not found"))).unwrap();
        assert!(err_row.failed);
        assert_eq!(err_row.severity, Severity::Error, "hard tool error should stay Error");
    }

    #[test]
    fn live_calls_use_retained_output_without_synthesising_an_elapsed_sample() {
        let args = json!({"path":"main.rs"});
        let mut call = Call {
            id: "call-1".into(),
            name: "read".into(),
            kind: ToolKind::from_call("read", true, &args),
            args,
            builtin: true,
            state: CallState::Streaming,
            started: Instant::now(),
            live: LiveOutput::default(),
        };
        let row = present(&Block::Call(call.clone())).unwrap();
        assert_eq!(row.facts, "Preparing");
        assert!(row.running && !row.detail);
        call.state = CallState::Running;
        call.live.push("partial output");
        let row = present(&Block::Call(call)).unwrap();
        assert_eq!(row.facts, "Running");
        assert!(row.running && row.detail);
    }
}
