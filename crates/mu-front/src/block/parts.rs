//! The pure pieces blocks are made of: what to show of a skill call, a bash footer, an answered
//! ask, a job's run time, a todo list. Nothing here knows a width or a colour.
use mu_base::events::SubagentStatus;
use mu_base::todo::{Phase, Status};
use mu_base::tool::{BashMeta, FileMeta, ToolMeta};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::style::Role;

/// The `timeout` argument's value that a bash call shows nothing for.
pub const DEFAULT_TIMEOUT_SECS: f64 = 300.0;

/// Ends every `>` quote at the first following line without `>`, as chat apps do, instead of
/// markdown's lazy continuation: a blank line is inserted there. Fenced code is left alone.
pub fn end_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let (mut fence, mut prev_quote) = (false, false);
    for (i, line) in text.split('\n').enumerate() {
        let t = line.trim_start();
        let quote = !fence && t.starts_with('>');
        if !quote && (t.starts_with("```") || t.starts_with("~~~")) {
            fence = !fence;
        }
        if prev_quote && !quote && !t.is_empty() {
            out.push('\n');
        }
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
        prev_quote = quote;
    }
    out
}

/// A `/skill:` invocation as `Context::skill_prompt` expands it: the envelope, then the user's args.
#[derive(Debug, PartialEq)]
pub struct SkillCall<'a> {
    pub name: &'a str,
    pub path: &'a str,
    pub args: &'a str,
}

/// Parses `<skill name="N" path="P">\n<body>\n</skill>` with optional `\n\n<args>` after it.
/// The path may contain quotes, since the writer does not escape it. The body ends at the first
/// `\n</skill>` that is followed by the end of the text or by the blank line before the args.
/// `None` for any other text, which then shows as it is.
pub fn skill_call(text: &str) -> Option<SkillCall<'_>> {
    const CLOSE: &str = "\n</skill>";
    let rest = text.strip_prefix("<skill name=\"")?;
    let (name, rest) = rest.split_once("\" path=\"")?;
    let (path, rest) = rest.split_once("\">\n")?;
    if name.is_empty() || path.is_empty() {
        return None;
    }
    let mut from = 0;
    while let Some(i) = rest[from..].find(CLOSE) {
        let after = &rest[from + i + CLOSE.len()..];
        if after.is_empty() {
            return Some(SkillCall { name, path, args: "" });
        }
        if let Some(args) = after.strip_prefix("\n\n").map(str::trim).filter(|a| !a.is_empty()) {
            return Some(SkillCall { name, path, args });
        }
        from += i + 1;
    }
    None
}

/// `p` with the home directory written as `~`.
pub fn tilde(p: &str, home: Option<&str>) -> String {
    match home.filter(|h| !h.is_empty()).and_then(|h| p.strip_prefix(h)) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => p.to_string(),
    }
}

/// Header target. A finished call shows the path its tool recorded; a call still running only has
/// the arguments, where edit's first input line is `[path#tag]` (the model's own text, not output).
pub fn summary(name: &str, args: &Value, meta: Option<&ToolMeta>) -> String {
    if let Some(ToolMeta::File(FileMeta { path, .. })) = meta
        && !path.is_empty()
    {
        return path.clone();
    }
    if name == "edit" {
        let first = args["input"].as_str().and_then(|s| s.lines().next()).unwrap_or("");
        let path = match first.strip_prefix("*** Edit File:") {
            Some(p) => p.trim().trim_end_matches(" all").trim_matches('"'),
            None => first.strip_prefix('[').unwrap_or(first).split(['#', ']']).next().unwrap_or("").trim(),
        };
        if !path.is_empty() {
            return path.to_string();
        }
    }
    mu_base::tool_summary::summary(name, args)
}

/// One footer fact: what it says and how loudly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Fact {
    Wall(f64),
    Exit(i32),
    TimedOut,
    Cancelled,
    Timeout(String),
    Artifact(u32),
    Running(u64),
    KillHint,
    Lines(usize),
    Note(String),
}

impl Fact {
    pub fn label(&self) -> String {
        match self {
            Fact::Wall(s) => format!("Wall: {s:.1}s"),
            Fact::Exit(c) => format!("Exit: {c}"),
            Fact::TimedOut => "timed out".into(),
            Fact::Cancelled => "cancelled".into(),
            Fact::Timeout(t) => t.clone(),
            Fact::Artifact(n) => format!("artifact://{n}"),
            Fact::Running(s) => format!("running {s}s"),
            Fact::KillHint => "Esc kills".into(),
            Fact::Lines(n) => format!("{n} lines"),
            Fact::Note(n) => n.clone(),
        }
    }

    pub fn role(&self) -> Role {
        match self {
            Fact::Exit(_) | Fact::TimedOut => Role::Err,
            _ => Role::Faint,
        }
    }
}

/// Timeout footer part from the call's `timeout` argument (seconds; 0 disables it). `None` when
/// it is absent or the default.
pub fn timeout_part(timeout: Option<f64>) -> Option<Fact> {
    let t = timeout.filter(|t| *t != DEFAULT_TIMEOUT_SECS)?;
    Some(Fact::Timeout(match t {
        0.0 => "Timeout: disabled".into(),
        t if t.fract() == 0.0 => format!("Timeout: {}s", t as u64),
        t => format!("Timeout: {t}s"),
    }))
}

/// The footer facts of a finished bash call, from what the tool recorded.
pub fn bash_facts(m: &BashMeta) -> Vec<Fact> {
    let mut f = Vec::new();
    if let Some(n) = m.artifact {
        f.push(Fact::Artifact(n));
    }
    if let Some(n) = &m.spill_note {
        f.push(Fact::Note(n.clone()));
    }
    if let Some(w) = m.wall_secs {
        f.push(Fact::Wall(w));
    }
    if m.cancelled {
        f.push(Fact::Cancelled);
    } else if m.timed_out {
        f.push(Fact::TimedOut);
    } else if let Some(c) = m.exit_code.filter(|c| *c != 0) {
        f.push(Fact::Exit(c));
    }
    f
}

/// How a `bash` job ended, as a footer fact. A clean `exit 0` says nothing, as a foreground run's
/// footer does.
pub fn exit_fact(note: Option<&str>) -> Option<Fact> {
    let note = note?;
    if let Some(code) = note.strip_prefix("exit ") {
        return match code.trim().parse::<i32>() {
            Ok(0) => None,
            Ok(c) => Some(Fact::Exit(c)),
            Err(_) => Some(Fact::Note(note.to_string())),
        };
    }
    Some(match note {
        "timed out" => Fact::TimedOut,
        "cancelled" => Fact::Cancelled,
        other => Fact::Note(other.to_string()),
    })
}

/// How long a job has run, or ran, in seconds; a running one has run until `now`.
pub fn job_secs(r: &SubagentStatus, now: std::time::SystemTime) -> f64 {
    let end = r.ended.unwrap_or(now);
    end.duration_since(r.started).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// `3.4s`, or `3m04s` past a minute.
pub fn run_time(secs: f64) -> String {
    if secs >= 60.0 { format!("{}m{:02}s", secs as u64 / 60, secs as u64 % 60) } else { format!("{secs:.1}s") }
}

/// Each question's answer from the tool text, in question order: the `id: ` line and the lines after
/// it, up to the next question's line. A custom answer or a note can span several lines.
pub fn answer_blocks(ids: &[&str], text: &str) -> Vec<Option<String>> {
    let mut out: Vec<Option<String>> = vec![None; ids.len()];
    let mut cur: Option<usize> = None;
    let mut next = 0;
    for line in text.lines() {
        if let Some(j) = (next..ids.len()).find(|&j| line.starts_with(&format!("{}: ", ids[j]))) {
            out[j] = Some(line.to_string());
            cur = Some(j);
            next = j + 1;
        } else if let Some(block) = cur.and_then(|j| out[j].as_mut()) {
            block.push('\n');
            block.push_str(line);
        }
    }
    out
}

/// The phases of a todo result that have tasks. `None` when the result carries none (a cleared
/// list), so the plain text shows instead.
pub fn todo_phases(details: Option<&Value>) -> Option<Vec<Phase>> {
    let phases: Vec<Phase> = serde_json::from_value(details?["phases"].clone()).ok()?;
    let phases: Vec<Phase> = phases.into_iter().filter(|p| !p.tasks.is_empty()).collect();
    (!phases.is_empty()).then_some(phases)
}

/// Tasks finished (completed or abandoned) and tasks in all.
pub fn todo_counts(phases: &[Phase]) -> (usize, usize) {
    let tasks = phases.iter().flat_map(|p| &p.tasks);
    (tasks.clone().filter(|t| matches!(t.status, Status::Completed | Status::Abandoned)).count(), tasks.count())
}

/// A task's mark, and the roles of the mark and of the text.
pub fn todo_mark(status: Status) -> (&'static str, Role, Role) {
    match status {
        Status::Completed => ("✓", Role::Ok, Role::Faint),
        Status::InProgress => ("▸", Role::Warn, Role::Warn),
        Status::Pending => ("○", Role::Faint, Role::Muted),
        Status::Abandoned => ("–", Role::Faint, Role::Faint),
        Status::Blocked => ("!", Role::Err, Role::Muted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::todo::Task;
    use serde_json::json;

    #[test]
    fn a_comment_under_a_quote_ends_it() {
        assert_eq!(end_quotes("> a\n> b\nc\n\n```\n> x\ny\n```"), "> a\n> b\n\nc\n\n```\n> x\ny\n```");
    }

    #[test]
    fn skill_call_parses_envelope() {
        let text = "<skill name=\"steward\" path=\"/x/SKILL.md\">\n# Body\n\nmore\n</skill>";
        assert_eq!(skill_call(text), Some(SkillCall { name: "steward", path: "/x/SKILL.md", args: "" }));
        let with_args = format!("{text}\n\nnext keyboard");
        assert_eq!(
            skill_call(&with_args),
            Some(SkillCall { name: "steward", path: "/x/SKILL.md", args: "next keyboard" })
        );
    }

    #[test]
    fn skill_call_handles_odd_paths_and_bodies() {
        let quoted = "<skill name=\"a\" path=\"/tmp/my \"odd\" dir/SKILL.md\">\nbody\n</skill>\n\ngo \"now\"";
        assert_eq!(
            skill_call(quoted),
            Some(SkillCall { name: "a", path: "/tmp/my \"odd\" dir/SKILL.md", args: "go \"now\"" })
        );
        // A closer inside the body that is not at the end of the text does not end the body.
        let nested = "<skill name=\"n\" path=\"/p\">\nx\n</skill>\ny\n</skill>\n\nargs";
        assert_eq!(skill_call(nested), Some(SkillCall { name: "n", path: "/p", args: "args" }));
    }

    #[test]
    fn skill_call_rejects_other_text() {
        for text in [
            "plain prompt",
            "<skill name=\"x\">\nbody\n</skill>",
            "<skill name=\"\" path=\"/p\">\nbody\n</skill>",
            "<skill name=\"x\" path=\"/p\">\nbody",
            "<skill name=\"x\" path=\"/p\">\nbody\n</skill>tail",
            "<skill name=\"x\" path=\"/p\">\nbody\n</skill>\n\n   ",
        ] {
            assert_eq!(skill_call(text), None, "{text:?}");
        }
    }

    #[test]
    fn tilde_abbreviates_home_only_at_a_boundary() {
        assert_eq!(tilde("/home/u/.agents/s", Some("/home/u")), "~/.agents/s");
        assert_eq!(tilde("/home/user2/s", Some("/home/u")), "/home/user2/s");
        assert_eq!(tilde("/opt/s", None), "/opt/s");
    }

    #[test]
    fn a_running_edit_names_its_file_from_the_arguments() {
        assert_eq!(summary("edit", &json!({"input": "[src/a.rs#B6C1]\n@@"}), None), "src/a.rs");
        assert_eq!(summary("edit", &json!({"input": "*** Edit File: \"b c.rs\" all\n"}), None), "b c.rs");
    }

    #[test]
    fn bash_footer_facts_come_from_the_recorded_meta() {
        let m = BashMeta { artifact: Some(2), wall_secs: Some(1.5), exit_code: Some(3), ..Default::default() };
        assert_eq!(bash_facts(&m), [Fact::Artifact(2), Fact::Wall(1.5), Fact::Exit(3)]);
        let m = BashMeta { timed_out: true, exit_code: Some(1), ..Default::default() };
        assert_eq!(bash_facts(&m), [Fact::TimedOut]);
        assert_eq!(Fact::Wall(2.04).label(), "Wall: 2.0s");
        assert_eq!((Fact::Exit(1).role(), Fact::KillHint.role()), (Role::Err, Role::Faint));
    }

    #[test]
    fn the_default_timeout_is_not_a_fact() {
        assert_eq!(timeout_part(None), None);
        assert_eq!(timeout_part(Some(300.0)), None);
        assert_eq!(timeout_part(Some(0.0)), Some(Fact::Timeout("Timeout: disabled".into())));
        assert_eq!(timeout_part(Some(60.0)), Some(Fact::Timeout("Timeout: 60s".into())));
        assert_eq!(timeout_part(Some(1.5)), Some(Fact::Timeout("Timeout: 1.5s".into())));
    }

    #[test]
    fn a_job_ends_as_a_fact() {
        assert_eq!(exit_fact(None), None);
        assert_eq!(exit_fact(Some("exit 0")), None);
        assert_eq!(exit_fact(Some("exit 2")), Some(Fact::Exit(2)));
        assert_eq!(exit_fact(Some("exit x")), Some(Fact::Note("exit x".into())));
        assert_eq!(exit_fact(Some("timed out")), Some(Fact::TimedOut));
        assert_eq!(exit_fact(Some("cancelled")), Some(Fact::Cancelled));
        assert_eq!(exit_fact(Some("lost")), Some(Fact::Note("lost".into())));
    }

    #[test]
    fn run_times_read_in_seconds_then_minutes() {
        assert_eq!(run_time(3.44), "3.4s");
        assert_eq!(run_time(184.0), "3m04s");
    }

    #[test]
    fn answers_keep_their_following_lines() {
        let text = "User answers:\na: yes\nand more\nb: no";
        assert_eq!(
            answer_blocks(&["a", "b", "c"], text),
            [Some("a: yes\nand more".to_string()), Some("b: no".to_string()), None]
        );
    }

    fn task(content: &str, status: Status) -> Task {
        Task { content: content.into(), status, blocker: None }
    }

    #[test]
    fn a_todo_result_keeps_the_phases_with_tasks() {
        let phases = vec![
            Phase { name: "a".into(), tasks: vec![task("x", Status::Completed), task("y", Status::Pending)] },
            Phase { name: "empty".into(), tasks: vec![] },
            Phase { name: "b".into(), tasks: vec![task("z", Status::Abandoned)] },
        ];
        let details = json!({ "phases": serde_json::to_value(&phases).unwrap() });
        let got = todo_phases(Some(&details)).unwrap();
        assert_eq!(got.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(todo_counts(&got), (2, 3));
        assert!(todo_phases(Some(&json!({"phases": []}))).is_none());
        assert!(todo_phases(None).is_none());
        assert_eq!(todo_mark(Status::Blocked), ("!", Role::Err, Role::Muted));
    }
}
