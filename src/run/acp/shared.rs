//! Version-neutral helpers shared by the ACP v1 and v2 adapters.

use mu_base::events::{
    ActionChoice, ActionInput, ActionSpec, Answer, AskQuestion, JobKind, ReviewRequest, SubagentStatus,
};
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope};
use mu_base::tool::{ToolMeta, ToolOutput};
use mu_tools::context::Context;
use mu_tools::mcp::config::{Kind as McpKind, McpServer};
use mu_tools::tools::summary;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Sessions per `session/list` page.
pub(super) const PAGE: usize = 100;

/// The modes a session offers: id, name, description. `default` is no mode; the rest are `command` modes.
pub(super) fn modes(ctx: &Context) -> Vec<(String, String, String)> {
    let mut out = vec![("default".to_string(), "Default".to_string(), "Read, edit and run commands".to_string())];
    out.extend(ctx.modes.iter().filter(|m| m.command).map(|m| (m.name.clone(), m.title(), m.description.clone())));
    out
}

pub(super) fn mode_id(mode: Option<&str>) -> &str {
    mode.unwrap_or("default")
}

/// The model id a `model` request waits for: an advertised id as is, or a role selector
/// (`@slow`, `@slow:high`) resolved the way `--model` is. Fails at once for anything else.
pub(super) fn model_target(
    value: &str,
    models: &[String],
    resolve: impl Fn(&str) -> Result<String, String>,
) -> Result<String, String> {
    if models.iter().any(|m| m == value) {
        Ok(value.into())
    } else if value.starts_with('@') {
        resolve(value)
    } else {
        Err(format!("unknown model {value}"))
    }
}

/// One `session/list` page out of `total` (already newest first and cut at `offset + PAGE + 1`),
/// and the cursor of the next page when more remain.
pub(super) fn page<T>(total: Vec<T>, offset: usize) -> (Vec<T>, Option<String>) {
    let more = total.len() > offset.saturating_add(PAGE);
    let items = total.into_iter().skip(offset).take(PAGE).collect();
    (items, more.then(|| offset.saturating_add(PAGE).to_string()))
}

/// A session listing row, before encoding into v1 or v2 wire types.
pub(super) struct ListedSession {
    pub id: String,
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub updated_at: String,
}

/// Canonical tool kind string shared by v1 and v2 adapters.
pub(super) fn tool_kind_str(name: &str, mode_tools: &[String]) -> &'static str {
    match name {
        "read" => "read",
        "grep" | "glob" => "search",
        "edit" | "write" => "edit",
        "bash" => "execute",
        "fetch" | "web_search" => "fetch",
        n if mode_tools.iter().any(|t| t == n) => "switch_mode",
        _ => "other",
    }
}

/// The files a call names, absolute: `path` for `read` and `write`, the `@@:open`, `@@:delete` and
/// `[path#tag]` headers of an `edit` input. Other schemes (`local://`) and tools name none.
pub(super) fn tool_paths(cwd: &Path, name: &str, args: &Value) -> Vec<PathBuf> {
    let mut raw: Vec<&str> = Vec::new();
    match name {
        "read" | "write" => raw.extend(args["path"].as_str()),
        "edit" => {
            let input = args["input"].as_str().unwrap_or("");
            // A sloppy payload's text rows may look like a hashline header.
            let sloppy = input.lines().any(|l| l.starts_with("@@:"));
            for line in input.lines() {
                if sloppy {
                    if let Some(path) = line.strip_prefix("@@:open ").or_else(|| line.strip_prefix("@@:delete ")) {
                        raw.push(path.trim().trim_matches('"'));
                    }
                } else if let Some((head, _)) = line.strip_prefix('[').and_then(|l| l.split_once(']'))
                    && let Some((path, _)) = head.split_once('#')
                {
                    raw.push(path);
                }
            }
        }
        _ => {}
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for p in raw.into_iter().filter(|p| !p.is_empty() && !p.contains("://")) {
        let abs = cwd.join(p);
        if !out.contains(&abs) {
            out.push(abs);
        }
    }
    out
}

pub(super) fn tool_title(cwd: &Path, name: &str, args: &Value, paths: &[PathBuf]) -> String {
    let shown = |p: &PathBuf| p.strip_prefix(cwd).unwrap_or(p).display().to_string();
    match (name, paths.is_empty()) {
        ("edit", false) => format!("edit: {}", paths.iter().map(shown).collect::<Vec<_>>().join(", ")),
        _ => match summary(name, args) {
            s if s.is_empty() => name.to_string(),
            s => format!("{name}: {s}"),
        },
    }
}

pub(super) fn raw_output_json(output: &ToolOutput) -> Value {
    match &output.meta {
        Some(ToolMeta::Bash(m)) => {
            let end = m.output_end.min(output.text.len());
            let body = if output.text.is_char_boundary(end) { &output.text[..end] } else { &output.text };
            json!({"output": body, "exitCode": m.exit_code.or((!m.failed()).then_some(0))})
        }
        _ => json!({"text": output.text}),
    }
}

pub(super) fn bash_exit_code(output: &ToolOutput) -> Option<i64> {
    match &output.meta {
        Some(ToolMeta::Bash(m)) => m.exit_code.or((!m.failed()).then_some(0)).map(i64::from),
        _ => Some(if output.is_error { 1 } else { 0 }),
    }
}

pub(super) fn job_id(name: &str) -> String {
    format!("job:{name}")
}

pub(super) fn job_text(j: &SubagentStatus) -> String {
    match j.kind {
        JobKind::Subagent => format!("{} tools · {}", j.tools, j.last).trim_end_matches(" · ").to_string(),
        JobKind::Bash => j.note.clone().unwrap_or_default(),
    }
}

/// Flattened plan entry before encoding into v1 or v2 wire types.
pub(super) struct PlanRow {
    pub content: String,
    pub status: PlanRowStatus,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PlanRowStatus {
    Pending,
    InProgress,
    Completed,
}

pub(super) fn plan_rows(phases: &Value) -> Vec<PlanRow> {
    let phases = phases.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut out = Vec::new();
    for ph in phases {
        for t in ph["tasks"].as_array().into_iter().flatten() {
            let mut content = t["content"].as_str().unwrap_or("").to_string();
            if phases.len() > 1 {
                content = format!("{}: {content}", ph["name"].as_str().unwrap_or(""));
            }
            let status = match t["status"].as_str() {
                Some("in_progress") => PlanRowStatus::InProgress,
                Some("completed") => PlanRowStatus::Completed,
                Some("abandoned") => {
                    content.push_str(" (abandoned)");
                    PlanRowStatus::Completed
                }
                Some("blocked") => {
                    match t["blocker"].as_str() {
                        Some(b) => content.push_str(&format!(" (blocked: {b})")),
                        None => content.push_str(" (blocked)"),
                    }
                    PlanRowStatus::Pending
                }
                _ => PlanRowStatus::Pending,
            };
            out.push(PlanRow { content, status });
        }
    }
    out
}

/// The enabled actions as offered to the client: those that keep this conversation first, so a
/// client that auto-approves continues here, then the rest in order.
pub(super) fn offered_actions(req: &ReviewRequest) -> Vec<&ActionSpec> {
    let enabled = || req.actions.iter().filter(|a| !a.disabled);
    enabled().filter(|a| a.keeps_context).chain(enabled().filter(|a| !a.keeps_context)).collect()
}

pub(super) fn review_choice_by_id(option_id: &str, req: &ReviewRequest) -> Option<ActionChoice> {
    let action = offered_actions(req).into_iter().find(|a| a.id == option_id)?;
    let text = (action.input == ActionInput::Required)
        .then(|| "Not approved yet. Stop and wait for the user's instructions.".to_string());
    Some(ActionChoice { id: action.id.clone(), text, model: None })
}

/// A tool call's approval options: answering once, then the scopes the prompt offers a grant for.
pub(super) const APPROVAL_OPTIONS: [(&str, &str, bool); 5] = [
    ("once", "Yes", false),
    ("session", "Yes, this session", true),
    ("project", "Always in this project", true),
    ("global", "Always everywhere", true),
    ("deny", "No", false),
];

pub(super) fn approval_options_for(req: &ApprovalRequest) -> impl Iterator<Item = (&'static str, &'static str, bool)> {
    let has_grant = req.grant.is_some();
    APPROVAL_OPTIONS.into_iter().filter(move |(id, ..)| has_grant || !matches!(*id, "session" | "project" | "global"))
}

pub(super) fn approval_decision_by_id(option_id: Option<&str>) -> ApprovalDecision {
    let scope = match option_id {
        Some("once") => ApprovalScope::Once,
        Some("session") => ApprovalScope::Session,
        Some("project") => ApprovalScope::Project,
        Some("global") => ApprovalScope::Global,
        _ => return ApprovalDecision::Deny { note: None },
    };
    ApprovalDecision::Allow { scope, note: None, patterns: None, model: None, secret: None }
}

pub(super) fn elicitation_message(questions: &[AskQuestion]) -> String {
    match questions {
        [q] => q.question.clone(),
        _ => "mu has some questions".to_string(),
    }
}

pub(super) fn answers_from_map(
    questions: &[AskQuestion],
    get_str: impl Fn(&str) -> Option<String>,
    get_str_array: impl Fn(&str) -> Option<Vec<String>>,
) -> Vec<Answer> {
    (0..questions.len())
        .map(|i| {
            let other_key = format!("q{i}_other");
            if let Some(t) = get_str(&other_key).map(|s| s.trim().to_string()).filter(|t| !t.is_empty()) {
                return Answer::Custom(t);
            }
            let key = format!("q{i}");
            if let Some(s) = get_str(&key).filter(|s| !s.is_empty()) {
                return Answer::Options(vec![s]);
            }
            if let Some(a) = get_str_array(&key).filter(|a| !a.is_empty()) {
                return Answer::Options(a);
            }
            if questions[i].skippable { Answer::Skipped } else { Answer::Cancelled }
        })
        .collect()
}

pub(super) fn stdio_mcp_server(
    name: String,
    command: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
) -> McpServer {
    let env_map: serde_json::Map<String, Value> =
        env.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
    let entry = json!({"command": command, "args": args, "env": env_map});
    McpServer {
        name,
        kind: McpKind::Stdio { command, args, env, cwd: None },
        auth: None,
        timeout_ms: None,
        instructions: true,
        string_ids: false,
        entry,
        raw_url: None,
    }
}

pub(super) fn http_mcp_server(name: String, url: String, headers: Vec<(String, String)>) -> McpServer {
    let header_map: serde_json::Map<String, Value> =
        headers.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
    let entry = json!({"url": url, "headers": header_map});
    McpServer {
        name,
        kind: McpKind::Http { url: url.clone(), headers },
        auth: None,
        timeout_ms: None,
        instructions: true,
        string_ids: false,
        entry,
        raw_url: Some(url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_target_resolves_roles_up_front_and_rejects_unknown_values() {
        let models = vec!["a/m".to_string()];
        let resolve = |s: &str| match s {
            "@slow" | "@slow:high" => Ok("b/n".to_string()),
            _ => Err(format!("model role {s} is not configured")),
        };
        assert_eq!(model_target("a/m", &models, resolve), Ok("a/m".into()));
        assert_eq!(model_target("@slow", &models, resolve), Ok("b/n".into()));
        assert_eq!(model_target("@slow:high", &models, resolve), Ok("b/n".into()));
        assert!(model_target("@nope", &models, resolve).unwrap_err().contains("not configured"));
        assert_eq!(model_target("x/y", &models, resolve), Err("unknown model x/y".into()));
    }

    #[test]
    fn a_listing_pages_by_offset_and_names_the_next_page() {
        let all = |n: usize| (0..n).collect::<Vec<_>>();
        assert_eq!(page(all(3), 0), (all(3), None));
        assert_eq!(page(all(100), 0), (all(100), None));
        let (items, next) = page(all(101), 0);
        assert_eq!((items.len(), next.as_deref()), (100, Some("100")));
        assert_eq!(page(all(101), 100), (vec![100], None));
        assert_eq!(page(all(201), 100).1.as_deref(), Some("200"));
        assert!(page(all(3), 10).0.is_empty());
    }

    #[test]
    fn modes_are_default_and_the_command_modes() {
        assert_eq!((mode_id(None), mode_id(Some("plan"))), ("default", "plan"));
        let ctx = Context { modes: mu_tools::context::builtin_modes(), ..Default::default() };
        let ids: Vec<String> = modes(&ctx).into_iter().map(|m| m.0).collect();
        assert_eq!(ids, ["default", "plan"]);
        assert_eq!(modes(&ctx)[1].1, "Plan");
    }

    #[test]
    fn an_edit_names_its_files_from_the_sloppy_headers() {
        let input = "@@:open src/a.rs\n@@:find\n[x#y]\n@@:rep\nb\n@@:open \"b c.rs\"\n@@:open local://plan.md\n";
        let paths = tool_paths(Path::new("/w"), "edit", &json!({"input": input}));
        assert_eq!(paths, [PathBuf::from("/w/src/a.rs"), PathBuf::from("/w/b c.rs")]);
    }

    #[test]
    fn an_edit_names_its_files_from_the_hashline_headers() {
        let input =
            "[src/a.rs#AB12]\nPUT 1.=1:\n+x\n[src/b.rs#CD34]\nPUT 2.=2:\n+y\n[local://plan.md#EF56]\nPUT 1.=1:\n+z\n";
        let paths = tool_paths(Path::new("/w"), "edit", &json!({"input": input}));
        assert_eq!(paths, [PathBuf::from("/w/src/a.rs"), PathBuf::from("/w/src/b.rs")]);
        assert_eq!(tool_title(Path::new("/w"), "edit", &json!({"input": input}), &paths), "edit: src/a.rs, src/b.rs");
    }
}
