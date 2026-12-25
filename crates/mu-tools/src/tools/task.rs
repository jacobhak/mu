use super::cache_fanout::PromptCacheFanout;
use super::subagent::{ArtifactAlloc, ChildControl, preview_result, run_child_controlled};
use super::{ToolCtx, Tools};
use crate::jobs::{Resumable, SpawnOpts};
use crate::permissions::Permissions;
use futures_util::future::join_all;
use mu_base::events::{EventTx, JobKind, SubagentState, SubagentStatus};
use mu_base::tool::ToolOutput;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// Hard cap on tasks per call and on running background jobs.
pub const MAX_TASKS: usize = 8;
/// Longest `timeout` a task may ask for, in seconds.
const MAX_TIMEOUT: u64 = 7200;

/// omp's bundled caps: a scout answers a slice, so its budget is half a worker's; a configured
/// budget can lower these but never raise them.
const BUNDLED_REQUEST_BUDGET: &[(&str, u32)] = &[("scout", 100), ("sonic", 100)];
/// The bundled cap for any other agent.
const DEFAULT_REQUEST_BUDGET: u32 = 200;

/// The soft request budget of `agent`: `configured` (`[task] soft_request_budget`), lowered to the
/// agent's bundled cap. 0 turns the guard off.
pub fn soft_request_budget(agent: &str, configured: u32) -> u32 {
    if configured == 0 {
        return 0;
    }
    let bundled = BUNDLED_REQUEST_BUDGET
        .iter()
        .find(|(name, _)| *name == agent)
        .map_or(DEFAULT_REQUEST_BUDGET, |(_, budget)| *budget);
    configured.min(bundled)
}

#[derive(Deserialize)]
pub struct Args {
    context: Option<String>,
    tasks: Vec<T>,
    #[serde(default)]
    wake: Wake,
}

/// When an interactive session is told of a background task's result.
#[derive(Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Wake {
    /// Notify the session as each task finishes.
    #[default]
    Each,
    /// With the results of the call's other `all` tasks.
    All,
}

#[derive(Deserialize)]
struct T {
    name: Option<String>,
    task: String,
    /// How open-ended the child's problem is. Required, as in omp: a spawn that cannot say what is
    /// already decided tends to hand over an open-ended survey instead of a slice.
    #[serde(rename = "solutionSpace")]
    _solution_space: String,
    agent: Option<String>,
    model: Option<String>,
    cwd: Option<String>,
    /// JSON Schema of the result; the subagent then returns validated `data`.
    #[serde(rename = "outputSchema")]
    output_schema: Option<Value>,
    /// Jobs (ids, or names of tasks in this call) that must succeed first.
    after: Option<Vec<String>>,
    /// A finished subagent job whose conversation this task continues.
    resume: Option<String>,
    timeout: Option<u64>,
    #[serde(rename = "maxRequests")]
    max_requests: Option<u32>,
    #[serde(rename = "maxCost")]
    max_cost: Option<f64>,
    /// Overrides the call's `wake`.
    wake: Option<Wake>,
}

macro_rules! guidance {
    () => {
        " Each task runs in a fresh context with its own tools and returns its final message.\n\n# Agents\n- `task` (default): can read, edit and run commands; prefer one agent to investigate and edit its slice.\n- `scout`: read-only (read, grep, glob, web); for research over code you have not mapped yet.\n\n# Delegation\nFan genuinely independent slices out in one `tasks[]` batch; do shared prerequisites inline and sequence only true dependencies. Shared edits need one integration owner; set interfaces in `context`. Tell tasks to skip build/lint/tests mid-flight and run them once afterward. Agents start blank, so never reference the conversation.\n\n# Format\n`context`: shared background (`# Goal`, `# Contract` interfaces); do not repeat it per task.\n`name`: CamelCase label.\n`solutionSpace`: how open-ended the child's problem is, whether the fix or design is given or which causes or designs remain open; volume of work does not widen it (`one fix: rename, names given`; `deadlock cause open, no repro`). NEVER name sibling agents or coordination.\n`task`: self-contained (`# Target` files and non-goals, `# Change` steps and APIs, `# Acceptance` observable result)."
    };
}

pub const DESCRIPTION: &str = concat!(
    "Run subagents in parallel and wait for all of them. A task's `cwd` (absolute existing directory, e.g. a git worktree) sets where it runs; the default is this session's directory.",
    guidance!()
);

pub const ASYNC_WAIT_DESCRIPTION: &str = concat!(
    "Spawn subagents in the background; job ids return immediately. At most 8 jobs run at once; more wait in a queue, and `after` holds a task until the jobs it names succeed and passes it their results. Results arrive as <system-notice> messages, or inline from `wait`. With `wake: \"all\"` (call or task) the call's results arrive together, though none waits long for a slow one; use it when you can only act on the set. `job_status` shows progress, `job_send` messages a running subagent, `job_cancel` stops one, and `resume` continues a finished subagent with a follow-up. A task's `cwd` (absolute existing directory, e.g. a git worktree) sets where it runs; the default is this session's directory.",
    guidance!()
);

/// `jobs`: background jobs exist, so a task may wait for other jobs (`after`) or continue a finished one (`resume`).
pub fn schema(names: &[&str], roles: &[&str], jobs: bool) -> Value {
    let mut agents = vec!["task", "scout"];
    agents.extend_from_slice(names);
    let mut item = json!({"type":"object","properties":{
        "name":{"type":"string"},
        "task":{"type":"string"},
        "agent":{"type":"string","enum":agents},
        "solutionSpace":{"type":"string","description":"How open-ended the child's problem is: the fix or design given, or which causes or designs remain open. Volume of work does not widen it."},
        "cwd":{"type":"string","description":"absolute path of an existing directory the task runs in (e.g. a git worktree); defaults to this session's directory"},
        "outputSchema":{"type":"object","description":"JSON Schema for this task's result. The subagent must submit matching JSON via `yield`; you get it back as a ```json block. Omit for a free-text answer."},
        "timeout":{"type":"integer","minimum":1,"maximum":MAX_TIMEOUT,"description":"Seconds; at the limit the subagent is told to wrap up and is cancelled 2 minutes later"},
        "maxRequests":{"type":"integer","minimum":1,"description":"Lower the soft request budget for this task: told to wrap up at it, stopped at 1.5x"},
        "maxCost":{"type":"number","exclusiveMinimum":0,"description":"USD this task may spend: told to wrap up at 80 %, stopped at the limit"}},"required":["task","solutionSpace"]});
    if jobs {
        item["properties"]["after"] = json!({
            "type": "array",
            "items": {"type": "string"},
            "description": "Job ids, or names of tasks in this call, to wait for. This task starts when they all succeed and gets their results in its context; it is not started if one fails"
        });
        item["properties"]["resume"] = json!({
            "type": "string",
            "description": "Id of a finished subagent job of this session: continue its conversation with `task` as the next prompt, in its directory and with its agent"
        });
    }
    if !roles.is_empty() {
        item["properties"]["model"] = json!({
            "type": "string",
            "enum": roles,
            "description": "Model role for this task; omit to run on the agent's model. Roles are listed under Delegation in the system prompt."
        });
    }
    let mut schema = json!({"type":"object","properties":{
        "context":{"type":"string","description":"shared background prepended to every task"},
        "tasks":{"type":"array","minItems":1,"maxItems":8,"items":item}},"required":["tasks"]});
    if jobs {
        let wake = |what: &str| json!({"type":"string","enum":["each","all"],"description":what});
        schema["properties"]["wake"] = wake(
            "\"each\" (default): each result arrives as it lands. \"all\": each is held briefly for the others, then they arrive together",
        );
        schema["properties"]["tasks"]["items"]["properties"]["wake"] =
            wake("Overrides the call's `wake` for this task");
    }
    schema
}

pub fn depth() -> u32 {
    std::env::var("MU_TASK_DEPTH").ok().and_then(|d| d.parse().ok()).unwrap_or(0)
}

/// The directory a task runs in: its `cwd` when given (absolute and existing), else `default`.
fn resolve_cwd(raw: Option<&str>, default: &Path) -> Result<PathBuf, String> {
    let Some(raw) = raw else { return Ok(default.to_path_buf()) };
    let p = Path::new(raw);
    if !p.is_absolute() {
        return Err(format!("task: cwd must be an absolute path: {raw}"));
    }
    if !p.is_dir() {
        return Err(format!("task: cwd does not exist or is not a directory: {raw}"));
    }
    Ok(p.to_path_buf())
}

impl Tools {
    pub async fn task(&self, a: Args, ctx: &ToolCtx) -> ToolOutput {
        if a.tasks.is_empty() || a.tasks.len() > MAX_TASKS {
            return ToolOutput::err("task: provide 1-8 tasks");
        }
        if let Some(e) =
            a.tasks.iter().filter_map(|t| t.output_schema.as_ref()).find_map(|s| mu_base::schema::check_schema(s).err())
        {
            return ToolOutput::err(format!("task: {e}"));
        }
        for t in &a.tasks {
            if t.timeout.is_some_and(|s| !(1..=MAX_TIMEOUT).contains(&s)) {
                return ToolOutput::err("task: timeout must be 1-7200 seconds");
            }
            if t.max_requests == Some(0) {
                return ToolOutput::err("task: maxRequests must be at least 1");
            }
            if t.max_cost.is_some_and(|c| c.is_nan() || c <= 0.0) {
                return ToolOutput::err("task: maxCost must be above 0");
            }
            if self.jobs.is_none() && (t.resume.is_some() || t.after.as_ref().is_some_and(|v| !v.is_empty())) {
                return ToolOutput::err("task: `after` and `resume` need an interactive session");
            }
        }
        let schemas: Vec<Option<&Value>> = a.tasks.iter().map(|t| t.output_schema.as_ref()).collect();
        let forced = ctx.mode.as_ref().and_then(|m| m.subagent.clone());
        let delegated = self.delegated.borrow().clone();
        // The finished jobs `resume` continues: they fix the agent and the directory.
        let mut resumed: Vec<Option<Resumable>> = Vec::new();
        for t in &a.tasks {
            let r = match (&t.resume, &self.jobs) {
                (Some(id), Some(jobs)) => match jobs.resumable(id) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        let mut out = ToolOutput::err(format!("task: resume: {e}"));
                        if let Some((head, _)) = e.split_once("; message it with") {
                            out.display = Some(format!("task: resume: {head}"));
                        }
                        return out;
                    }
                },
                _ => None,
            };
            if let Some(r) = &r
                && resumed.iter().flatten().any(|o| o.session == r.session)
            {
                return ToolOutput::err(format!(
                    "task: resume: `{}` is continued by two tasks of this call",
                    t.resume.as_deref().unwrap_or_default()
                ));
            }
            resumed.push(r);
        }
        // (name, agent, task, cwd, model)
        let specs: Vec<(String, String, String, PathBuf, Option<String>)> = match a
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| -> Result<_, String> {
                let prior = resumed[i].as_ref();
                let id = t.resume.as_deref().unwrap_or_default();
                if let (Some(r), Some(asked)) = (prior, t.agent.as_deref())
                    && r.agent != asked
                {
                    return Err(format!("task: resume: `{id}` ran as `{}`; leave `agent` out", r.agent));
                }
                if let (Some(r), Some(asked)) = (prior, t.cwd.as_deref())
                    && Path::new(asked) != r.cwd
                {
                    return Err(format!("task: resume: `{id}` ran in {}; leave `cwd` out", r.cwd.display()));
                }
                let agent = forced
                    .as_deref()
                    .or(prior.map(|r| r.agent.as_str()))
                    .unwrap_or_else(|| t.agent.as_deref().unwrap_or("task"));
                let cwd = match prior {
                    Some(r) => resolve_cwd(r.cwd.to_str(), &self.cwd)?,
                    None => resolve_cwd(t.cwd.as_deref(), &self.cwd)?,
                };
                let model =
                    t.model.as_deref().map(|m| if m.starts_with('@') { m.to_string() } else { format!("@{m}") });
                if let Some(m) = &model
                    && !delegated.contains(m)
                {
                    let list = if delegated.is_empty() {
                        "no model roles are offered".to_string()
                    } else {
                        format!("offered: {}", delegated.join(", "))
                    };
                    return Err(format!("task: model `{m}` is not offered; {list}"));
                }
                Ok((
                    t.name.clone().or_else(|| t.resume.clone()).unwrap_or_else(|| format!("Task{}", i + 1)),
                    agent.to_string(),
                    t.task.clone(),
                    cwd,
                    model,
                ))
            })
            .collect::<Result<_, String>>()
        {
            Ok(s) => s,
            Err(e) => return ToolOutput::err(e),
        };
        let parent = self.session.path.borrow().clone();
        #[cfg(any(test, feature = "test-support"))]
        let self_exe = self.child_exe.clone().map_or_else(mu_common::paths::self_exe, Ok);
        #[cfg(not(any(test, feature = "test-support")))]
        let self_exe = mu_common::paths::self_exe();
        let exe = match self_exe {
            Ok(e) => e,
            Err(e) => return ToolOutput::err(format!("cannot locate mu executable: {e}")),
        };
        let payload = |i: usize, agent: &str, task: &str, schema: Option<&Value>, model: Option<&str>| {
            let mut p = json!({
                "task": task, "context": a.context, "agent": agent, "parentSession": parent,
                "toolArm": super::arm_payload(self.tool_arm.get())
            });
            p["permissions"] = self.permissions.inherit_json();
            if let Some(s) = self.plugins.mcp_scope() {
                p["mcpServers"] = json!(s);
            }
            if let Some(s) = schema {
                p["outputSchema"] = s.clone();
            }
            if let Some(m) = model {
                p["model"] = json!(m);
            }
            if let Some(n) = a.tasks[i].max_requests {
                p["requestBudget"] = json!(n);
            }
            if let Some(c) = a.tasks[i].max_cost {
                p["maxCost"] = json!(c);
            }
            if let Some(r) = &resumed[i] {
                p["resume"] = json!(r.session);
            }
            p
        };
        let timeouts: Vec<Option<Duration>> = a.tasks.iter().map(|t| t.timeout.map(Duration::from_secs)).collect();

        if let Some(jobs) = &self.jobs {
            if let Err(e) = jobs.check_queue(specs.len()) {
                return ToolOutput::err(format!("task: {e}"));
            }
            let mut ids: Vec<String> = Vec::new();
            for (name, ..) in &specs {
                let id = (1..)
                    .map(|n| if n == 1 { name.clone() } else { format!("{name}-{n}") })
                    .find(|c| jobs.unique_id(c) == *c && !ids.contains(c))
                    .unwrap_or_default();
                ids.push(id);
            }
            let after = match resolve_after(&a.tasks, &specs, &ids, |e| jobs.state_of(e).is_some()) {
                Ok(v) => v,
                Err(e) => return ToolOutput::err(e),
            };
            let wave = jobs.new_wave();
            for (i, (_, agent, task, cwd, model)) in specs.iter().enumerate() {
                jobs.enqueue_subagent(
                    ids[i].clone(),
                    agent.clone(),
                    exe.clone(),
                    cwd.clone(),
                    payload(i, agent, task, schemas[i], model.as_deref()),
                    self.permissions.clone(),
                    self.artifact_dir(),
                    SpawnOpts {
                        after: after[i].clone(),
                        timeout: timeouts[i],
                        call: Some(ctx.call_id.clone()),
                        wave: (a.tasks[i].wake.unwrap_or(a.wake) == Wake::All).then_some(wave),
                        fanout: Some(self.fanout.clone()),
                    },
                );
            }
            jobs.pump();
            let started: Vec<String> = specs
                .iter()
                .zip(&ids)
                .zip(&after)
                .map(|(((_, agent, ..), id), after)| format!("{id} ({agent}){}", queued_note(jobs, id, after)))
                .collect();
            let next = "When each finishes, mu automatically starts your next turn with its result; use `wait` to block on results now, `job_status` to look at progress, and `job_send` to redirect a running one. Until then, do other work that does not depend on them.";
            return ToolOutput::ok(format!(
                "Started {} background job(s): {}\n{next}",
                started.len(),
                started.join(", ")
            ))
            .with_display("");
        }
        let alloc = || self.next_artifact();
        let how = Starter { exe: &exe, timeouts: &timeouts, fanout: &self.fanout };
        run_foreground(&specs, &schemas, &how, &payload, &ctx.cancel, &ctx.events, &self.permissions, &self.cwd, &alloc)
            .await
    }
}

/// The ids each task waits for: its `after` entries as the ids of this call's tasks or of existing
/// jobs. Errs on an unknown job, a task waiting for itself and a cycle among this call's tasks.
fn resolve_after(
    tasks: &[T],
    specs: &[(String, String, String, PathBuf, Option<String>)],
    ids: &[String],
    exists: impl Fn(&str) -> bool,
) -> Result<Vec<Vec<String>>, String> {
    let by_name: HashMap<&str, &str> = specs.iter().zip(ids).map(|(s, id)| (s.0.as_str(), id.as_str())).collect();
    let mut resolved: Vec<Vec<String>> = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        let mut deps: Vec<String> = Vec::new();
        for e in t.after.iter().flatten() {
            let id = match by_name.get(e.as_str()) {
                Some(id) => (*id).to_string(),
                None if exists(e) => e.clone(),
                None => return Err(format!("task: `after` names unknown job `{e}`")),
            };
            if id == ids[i] {
                return Err(format!("task: `{}` cannot wait for itself", specs[i].0));
            }
            if !deps.contains(&id) {
                deps.push(id);
            }
        }
        resolved.push(deps);
    }
    // A cycle can only run through this call's own tasks.
    let edges: Vec<Vec<usize>> =
        resolved.iter().map(|deps| deps.iter().filter_map(|d| ids.iter().position(|i| i == d)).collect()).collect();
    // 0 unvisited, 1 on the current path, 2 done.
    let mut mark = vec![0u8; tasks.len()];
    let mut path: Vec<usize> = Vec::new();
    for start in 0..tasks.len() {
        if let Some(cycle) = find_cycle(start, &edges, &mut mark, &mut path) {
            let names: Vec<&str> = cycle.iter().map(|&i| specs[i].0.as_str()).collect();
            return Err(format!("task: `after` forms a cycle: {}", names.join(" → ")));
        }
    }
    Ok(resolved)
}

fn find_cycle(at: usize, edges: &[Vec<usize>], mark: &mut [u8], path: &mut Vec<usize>) -> Option<Vec<usize>> {
    match mark[at] {
        1 => {
            let from = path.iter().position(|&p| p == at).unwrap_or(0);
            let mut cycle = path[from..].to_vec();
            cycle.push(at);
            return Some(cycle);
        }
        2 => return None,
        _ => {}
    }
    mark[at] = 1;
    path.push(at);
    for &next in &edges[at] {
        if let Some(c) = find_cycle(next, edges, mark, path) {
            return Some(c);
        }
    }
    path.pop();
    mark[at] = 2;
    None
}

/// What the started-jobs line says about a job that is not running yet.
fn queued_note(jobs: &crate::jobs::JobsHandle, id: &str, after: &[String]) -> String {
    use mu_base::events::SubagentState;
    match jobs.state_of(id) {
        Some(SubagentState::Queued) => {
            let waiting: Vec<&str> =
                after.iter().map(String::as_str).filter(|d| jobs.state_of(d) != Some(SubagentState::Done)).collect();
            if waiting.is_empty() {
                " [queued: no free slot]".to_string()
            } else {
                format!(" [queued: waits for {}]", waiting.join(", "))
            }
        }
        Some(SubagentState::Failed) => " [not started: a job it waited for failed]".to_string(),
        _ => String::new(),
    }
}

/// What starts a foreground task's child: this executable, and each task's time limit.
struct Starter<'a> {
    exe: &'a Path,
    /// Each task's time limit.
    timeouts: &'a [Option<Duration>],
    fanout: &'a Rc<PromptCacheFanout>,
}

/// Builds one child's task payload: the task's index, agent, prompt, output schema and model role.
type Payload<'a> = dyn Fn(usize, &str, &str, Option<&Value>, Option<&str>) -> Value + 'a;

/// Runs every task to completion in this call; each row's progress is reported in `details`, and an
/// approval a task needs is asked in the parent's UI.
#[allow(clippy::too_many_arguments)]
async fn run_foreground(
    specs: &[(String, String, String, PathBuf, Option<String>)],
    schemas: &[Option<&Value>],
    how: &Starter<'_>,
    payload: &Payload<'_>,
    cancel: &tokio_util::sync::CancellationToken,
    events: &EventTx,
    perms: &Rc<Permissions>,
    cwd: &Path,
    alloc: ArtifactAlloc<'_>,
) -> ToolOutput {
    let rows = RefCell::new(
        specs
            .iter()
            .map(|(n, a, t, c, _)| SubagentStatus {
                name: n.clone(),
                agent: a.clone(),
                tools: 0,
                last: String::new(),
                state: SubagentState::Running,
                kind: JobKind::Subagent,
                cwd: c.clone(),
                task: t.clone(),
                started: std::time::SystemTime::now(),
                ended: None,
                delivered: true,
                note: None,
                session: None,
                model: None,
                ports: Vec::new(),
                call: None,
                result_line: None,
            })
            .collect::<Vec<_>>(),
    );
    let futs = specs.iter().enumerate().map(|(i, (name, agent, task, cwd, model))| {
        let rows = &rows;
        let payload = payload(i, agent, task, schemas[i], model.as_deref());
        let label = format!("{name} ({agent})");
        async move {
            let out = run_child_controlled(
                how.exe,
                cwd,
                &payload,
                cancel,
                |name, summary| {
                    let mut r = rows.borrow_mut();
                    r[i].tools += 1;
                    r[i].last = format!("{name} {summary}");
                },
                |_| {},
                |model| rows.borrow_mut()[i].model = Some(model.to_string()),
                Some(&|r| perms.forward(events, &label, r)),
                ChildControl { steer: None, timeout: how.timeouts[i], fanout: Some(how.fanout.clone()) },
            )
            .await;
            rows.borrow_mut()[i].state = if out.ok { SubagentState::Done } else { SubagentState::Failed };
            out
        }
    });
    let outs = join_all(futs).await;
    let all_failed = outs.iter().all(|o| !o.ok);
    let text = specs
        .iter()
        .zip(&outs)
        .map(|((n, a, _, _, _), o)| {
            format!("## {n} ({a}) — {}\n{}", if o.ok { "ok" } else { "failed" }, preview_result(&o.text, cwd, alloc))
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut res = if all_failed { ToolOutput::err(text) } else { ToolOutput::ok(text) };
    res.details = Some(json!({"subagents": rows.borrow().iter().zip(&outs).map(|(r, o)| {
        let mut s = json!({"name": r.name, "agent": r.agent, "model": r.model, "tools": r.tools, "cost": o.cost});
        if let Some(d) = &o.data {
            s["data"] = d.clone();
        }
        s
    }).collect::<Vec<_>>()}));
    res
}

#[cfg(test)]
mod schema_tests {
    #[test]
    fn schema_enum_includes_custom_agents() {
        let s = super::schema(&["x"], &[], false);
        assert_eq!(
            s["properties"]["tasks"]["items"]["properties"]["agent"]["enum"],
            serde_json::json!(["task", "scout", "x"])
        );
    }

    #[test]
    fn the_model_field_is_offered_only_with_roles() {
        let s = super::schema(&[], &["@w"], false);
        assert_eq!(s["properties"]["tasks"]["items"]["properties"]["model"]["enum"], serde_json::json!(["@w"]));
        assert!(super::schema(&[], &[], false)["properties"]["tasks"]["items"]["properties"].get("model").is_none());
    }

    #[test]
    fn after_and_resume_are_offered_only_with_jobs() {
        let props = |jobs| super::schema(&[], &[], jobs)["properties"]["tasks"]["items"]["properties"].clone();
        let (with, without) = (props(true), props(false));
        assert!(with.get("after").is_some() && with.get("resume").is_some());
        assert!(without.get("after").is_none() && without.get("resume").is_none());
        for p in [&with, &without] {
            assert!(p.get("timeout").is_some() && p.get("maxRequests").is_some() && p.get("maxCost").is_some());
        }
    }

    #[test]
    fn tasks_is_required_at_the_top_level() {
        let s = super::schema(&[], &[], false);
        assert_eq!(s["required"], serde_json::json!(["tasks"]));
        assert!(s["properties"]["tasks"].get("required").is_none());
    }
}

#[cfg(test)]
mod cwd_tests {
    use super::*;
    use crate::tools::subagent::{run_child, run_child_observed};
    use tokio_util::sync::CancellationToken;

    #[test]
    fn schema_accepts_an_optional_cwd_per_task() {
        let s = schema(&[], &[], false);
        assert_eq!(s["properties"]["tasks"]["items"]["properties"]["cwd"]["type"], "string");
        assert_eq!(s["properties"]["tasks"]["items"]["required"], json!(["task", "solutionSpace"]));
    }

    #[test]
    fn resolve_cwd_defaults_and_rejects_relative_or_missing_paths() {
        let d = std::env::temp_dir();
        assert_eq!(resolve_cwd(None, &d).unwrap(), d);
        assert_eq!(resolve_cwd(d.to_str(), Path::new("/")).unwrap(), d);
        assert!(resolve_cwd(Some("relative/dir"), &d).unwrap_err().contains("absolute"));
        assert!(resolve_cwd(Some("/definitely/not/a/dir-mu"), &d).unwrap_err().contains("does not exist"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn child_runs_in_the_given_dir() {
        let base = std::env::temp_dir().join(format!("mu-task-cwd-{}", std::process::id()));
        let dir = base.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = base.join("fake-mu");
        mu_testutil::write_executable(
            &exe,
            "#!/bin/sh\nprintf '{\"type\":\"result\",\"text\":\"%s\"}\\n' \"$(pwd -P)\"\n",
        );
        let out = tokio::task::LocalSet::new()
            .run_until(run_child(&exe, &dir, &json!({}), &CancellationToken::new(), |_, _| {}))
            .await;
        assert!(out.ok, "{}", out.text);
        assert_eq!(out.text, dir.canonicalize().unwrap().display().to_string());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_childs_session_line_reaches_the_observer_before_the_result() {
        let base = std::env::temp_dir().join(format!("mu-task-session-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("fake-mu");
        let script = "#!/bin/sh\ncat <<'EOF'\n{\"type\":\"model\",\"label\":\"smol · a/b\"}\n{\"type\":\"session\",\"path\":\"/s/child.jsonl\"}\n{\"type\":\"tool\",\"name\":\"read\",\"summary\":\"x\"}\n{\"type\":\"result\",\"text\":\"ok\"}\nEOF\n";
        mu_testutil::write_executable(&exe, script);
        let seen = RefCell::new(Vec::new());
        let out = tokio::task::LocalSet::new()
            .run_until(run_child_observed(
                &exe,
                &base,
                &json!({}),
                &CancellationToken::new(),
                |n, _| seen.borrow_mut().push(format!("tool {n}")),
                |p| seen.borrow_mut().push(format!("session {p}")),
                |m| seen.borrow_mut().push(format!("model {m}")),
                None,
            ))
            .await;
        assert!(out.ok, "{}", out.text);
        assert_eq!(*seen.borrow(), ["model smol · a/b", "session /s/child.jsonl", "tool read"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod typed_tests {
    use super::*;
    use crate::tools::subagent::{Outcome, run_child};
    use tokio_util::sync::CancellationToken;

    async fn child(line: &str, payload: Value) -> Outcome {
        let base = std::env::temp_dir().join(format!("mu-task-typed-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("fake-mu");
        mu_testutil::write_executable(&exe, format!("#!/bin/sh\ncat <<'EOF'\n{line}\nEOF\n"));
        let out = tokio::task::LocalSet::new()
            .run_until(run_child(&exe, &base, &payload, &CancellationToken::new(), |_, _| {}))
            .await;
        let _ = std::fs::remove_dir_all(&base);
        out
    }

    #[test]
    fn schema_accepts_an_optional_output_schema_per_task() {
        let s = schema(&[], &[], false);
        assert_eq!(s["properties"]["tasks"]["items"]["properties"]["outputSchema"]["type"], "object");
        assert_eq!(s["properties"]["tasks"]["items"]["required"], json!(["task", "solutionSpace"]));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn data_is_returned_as_a_json_block_and_as_value() {
        let o = child(
            r#"{"type":"result","text":"x","isError":false,"data":{"n":1},"schemaOk":true}"#,
            json!({"outputSchema":{}}),
        )
        .await;
        assert!(o.ok);
        assert_eq!(o.data, Some(json!({"n": 1})));
        assert!(o.text.starts_with("```json\n") && o.text.contains("\"n\": 1"), "{}", o.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn old_format_result_still_gives_text() {
        let o = child(r#"{"type":"result","text":"plain","isError":false}"#, json!({})).await;
        assert_eq!((o.ok, o.text.as_str(), o.data), (true, "plain", None));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_schema_task_without_data_fails() {
        let o = child(r#"{"type":"result","text":"prose","isError":false}"#, json!({"outputSchema":{"type":"object"}}))
            .await;
        assert!(!o.ok && o.data.is_none());
        assert!(o.text.contains("no schema-validated data"), "{}", o.text);
        let o = child(
            r#"{"type":"result","text":"no valid result submitted","isError":true,"schemaOk":false}"#,
            json!({"outputSchema":{}}),
        )
        .await;
        assert!(!o.ok);
    }

    /// omp requires the spawn to say how open the child's problem is: no declaration, no spawn.
    #[test]
    fn a_task_must_declare_its_solution_space() {
        let missing = serde_json::from_value::<Args>(json!({"tasks":[{"task":"x"}]}));
        let err = missing.err().expect("solutionSpace is required").to_string();
        assert!(err.contains("solutionSpace"), "{err}");
        let ok = serde_json::from_value::<Args>(json!({"tasks":[{"task":"x","solutionSpace":"one fix: given"}]}));
        assert!(ok.is_ok());
    }

    #[test]
    fn a_budget_lowers_but_never_raises_the_bundled_cap() {
        assert_eq!(soft_request_budget("scout", 200), 100, "a scout is capped at 100");
        assert_eq!(soft_request_budget("task", 200), 200);
        assert_eq!(soft_request_budget("scout", 50), 50, "a lower configured budget applies");
        assert_eq!(soft_request_budget("task", 300), 200, "a worker never rises above 200");
        assert_eq!(soft_request_budget("other", 200), 200, "an unnamed agent gets the default");
        assert_eq!(soft_request_budget("scout", 0), 0, "0 turns the guard off");
    }

    /// Echoes the task payload it read so the test can see it.
    const ECHO_CHILD: &str = r#"#!/bin/sh
IFS= read -r line
escaped=$(printf '%s' "$line" | sed 's/"/\\"/g')
printf '{"type":"result","text":"%s"}\n' "$escaped"
"#;

    fn ctx() -> ToolCtx {
        let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
        ToolCtx {
            events,
            cancel: Default::default(),
            call_id: "c".into(),
            mode: None,
            wait_interrupt: None,
            command_secret: None,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_task_model_must_be_offered_and_reaches_the_child_payload() {
        let base = std::env::temp_dir().join(format!("mu-task-model-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("fake-mu");
        mu_testutil::write_executable(&exe, ECHO_CHILD);
        let mut t = Tools::for_test();
        t.child_exe = Some(exe);
        let args = || -> Args {
            serde_json::from_value(json!({"tasks":[{"task":"x","solutionSpace":"one fix: given","model":"@nope"}]}))
                .unwrap()
        };
        let out = t.task(args(), &ctx()).await;
        assert!(out.is_error && out.text.contains("not offered; no model roles are offered"), "{}", out.text);
        *t.delegated.borrow_mut() = vec!["@w".into()];
        let out = t.task(args(), &ctx()).await;
        assert!(out.is_error && out.text.contains("not offered; offered: @w"), "{}", out.text);

        let a: Args =
            serde_json::from_value(json!({"tasks":[{"task":"x","solutionSpace":"one fix: given","model":"w"}]}))
                .unwrap();
        let out = tokio::task::LocalSet::new().run_until(t.task(a, &ctx())).await;
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains(r#""model":"@w""#), "{}", out.text);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn bad_output_schema_is_rejected_before_spawning() {
        let t = Tools::for_test();
        let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = ToolCtx {
            events,
            cancel: Default::default(),
            call_id: "c".into(),
            mode: None,
            wait_interrupt: None,
            command_secret: None,
        };
        let a: Args = serde_json::from_value(
            json!({"tasks":[{"task":"x","solutionSpace":"one fix: given","outputSchema":{"type":"bogus"}}]}),
        )
        .unwrap();
        let out = t.task(a, &ctx).await;
        assert!(out.is_error && out.text.contains("outputSchema"), "{}", out.text);
    }
}

#[cfg(test)]
mod scheduling_tests {
    use super::*;
    use crate::jobs::JobsHandle;

    fn ctx() -> ToolCtx {
        let (events, _rx) = tokio::sync::mpsc::unbounded_channel();
        ToolCtx {
            events,
            cancel: Default::default(),
            call_id: "c".into(),
            mode: None,
            wait_interrupt: None,
            command_secret: None,
        }
    }

    fn args(tasks: Value) -> Args {
        let tasks: Vec<Value> = tasks
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                let mut t = t.clone();
                t["solutionSpace"] = json!("one fix: given");
                t
            })
            .collect();
        serde_json::from_value(json!({ "tasks": tasks })).unwrap()
    }

    fn resolve(tasks: Value, existing: &[&str]) -> Result<Vec<Vec<String>>, String> {
        let a = args(tasks);
        let specs: Vec<(String, String, String, PathBuf, Option<String>)> = a
            .tasks
            .iter()
            .map(|t| (t.name.clone().unwrap(), "scout".into(), t.task.clone(), PathBuf::new(), None))
            .collect();
        let ids: Vec<String> = specs.iter().map(|s| s.0.clone()).collect();
        resolve_after(&a.tasks, &specs, &ids, |e| existing.contains(&e))
    }

    #[test]
    fn after_names_tasks_of_this_call_or_existing_jobs() {
        let r = resolve(json!([{"name":"a","task":"x"},{"name":"b","task":"y","after":["a","old","a"]}]), &["old"])
            .unwrap();
        assert_eq!(r, [Vec::<String>::new(), vec!["a".to_string(), "old".to_string()]]);
    }

    #[test]
    fn after_rejects_unknown_self_and_cyclic_waits() {
        let e = resolve(json!([{"name":"a","task":"x","after":["zz"]}]), &[]).unwrap_err();
        assert_eq!(e, "task: `after` names unknown job `zz`");
        let e = resolve(json!([{"name":"a","task":"x","after":["a"]}]), &[]).unwrap_err();
        assert_eq!(e, "task: `a` cannot wait for itself");
        let e = resolve(json!([{"name":"a","task":"x","after":["b"]},{"name":"b","task":"y","after":["a"]}]), &[])
            .unwrap_err();
        assert_eq!(e, "task: `after` forms a cycle: a → b → a");
        let ok = resolve(
            json!([{"name":"a","task":"x"},{"name":"b","task":"y","after":["a"]},{"name":"c","task":"z","after":["a","b"]}]),
            &[],
        );
        assert!(ok.is_ok(), "a diamond is not a cycle: {ok:?}");
    }

    #[tokio::test]
    async fn limits_and_background_only_fields_are_checked() {
        let t = Tools::for_test();
        for (field, text) in [
            (json!({"timeout": 0}), "task: timeout must be 1-7200 seconds"),
            (json!({"timeout": 7201}), "task: timeout must be 1-7200 seconds"),
            (json!({"maxRequests": 0}), "task: maxRequests must be at least 1"),
            (json!({"maxCost": 0.0}), "task: maxCost must be above 0"),
            (json!({"after": ["x"]}), "task: `after` and `resume` need an interactive session"),
            (json!({"resume": "x"}), "task: `after` and `resume` need an interactive session"),
        ] {
            let mut task = json!({"task": "x"});
            task.as_object_mut().unwrap().extend(field.as_object().unwrap().clone());
            let out = t.task(args(json!([task])), &ctx()).await;
            assert!(out.is_error && out.text == text, "{}", out.text);
        }
    }

    fn with_jobs() -> (Tools, Rc<JobsHandle>, tokio::sync::mpsc::UnboundedReceiver<()>) {
        let mut t = Tools::for_test();
        let (wake, woken) = tokio::sync::mpsc::unbounded_channel();
        let (events, _erx) = tokio::sync::mpsc::unbounded_channel();
        let jobs = JobsHandle::new(wake, events);
        t.jobs = Some(jobs.clone());
        (t, jobs, woken)
    }

    #[tokio::test]
    async fn resume_needs_a_finished_local_subagent_and_after_a_known_job() {
        let (t, jobs, _woken) = with_jobs();
        let out = t.task(args(json!([{"task": "x", "resume": "nope"}])), &ctx()).await;
        assert!(out.is_error && out.text == "task: resume: no job `nope`", "{}", out.text);
        jobs.push_running("run");
        let out = t.task(args(json!([{"task": "x", "resume": "run"}])), &ctx()).await;
        assert!(out.is_error && out.text.contains("is still running"), "{}", out.text);
        let out = t.task(args(json!([{"task": "x", "after": ["ghost"]}])), &ctx()).await;
        assert!(out.is_error && out.text == "task: `after` names unknown job `ghost`", "{}", out.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn wake_all_holds_a_task_skipped_due_to_an_already_failed_job() {
        let (t, jobs, mut woken) = with_jobs();
        jobs.push_running("failed");
        jobs.finish("failed", false, "error");
        assert!(jobs.discard_result("failed"));
        jobs.push_running("running");

        tokio::task::LocalSet::new()
            .run_until(async {
                let mut a = args(json!([
                    {"name": "skipped", "task": "x", "after": ["failed"]},
                    {"name": "sibling", "task": "y", "after": ["running"]},
                ]));
                a.wake = Wake::All;
                let out = t.task(a, &ctx()).await;
                assert!(!out.is_error, "{}", out.text);
                assert_eq!(jobs.state_of("skipped"), Some(SubagentState::Failed));
                assert_eq!(jobs.state_of("sibling"), Some(SubagentState::Queued));
                assert!(woken.try_recv().is_err(), "the skipped task must not wake the session early");
                assert!(jobs.take_undelivered().is_empty());

                assert_eq!(jobs.kill(Some("sibling")), 1);
                assert!(woken.try_recv().is_ok() && woken.try_recv().is_err());
                let ids: Vec<String> = jobs.take_undelivered().into_iter().map(|d| d.id).collect();
                assert_eq!(ids, ["skipped", "sibling"]);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn wake_all_holds_a_result_for_its_siblings_unless_the_task_opts_out() {
        let base = std::env::temp_dir().join(format!("mu-task-wake-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("fake-mu");
        // A "slow" task runs until something more is written to it.
        mu_testutil::write_executable(
            &exe,
            "#!/bin/sh\nIFS= read -r task\ncase \"$task\" in *slow*) IFS= read -r line;; esac\n\
             printf '{\"type\":\"result\",\"text\":\"ok\"}\\n'\n",
        );
        let (mut t, jobs, _woken) = with_jobs();
        t.child_exe = Some(exe);
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut a = args(json!([
                    {"name": "held", "task": "x"},
                    {"name": "alone", "task": "x", "wake": "each"},
                    {"name": "open", "task": "slow"},
                ]));
                a.wake = Wake::All;
                let out = t.task(a, &ctx()).await;
                assert!(!out.is_error, "{}", out.text);
                let done = |id| jobs.state_of(id) == Some(mu_base::events::SubagentState::Done);
                mu_testutil::wait_until("the quick tasks", || done("held") && done("alone")).await;
                let ids: Vec<String> = jobs.take_undelivered().into_iter().map(|d| d.id).collect();
                assert_eq!(ids, ["alone"]);
                jobs.kill(None);
            })
            .await;
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod approval_tests {
    use super::*;
    use crate::tools::subagent::run_child_observed;
    use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope};
    use tokio_util::sync::CancellationToken;

    /// A child that reads its task line, asks for approval, then echoes the answer it got back.
    const CHILD: &str = r#"#!/bin/sh
IFS= read -r task
printf '%s\n' '{"type":"approve","id":1,"request":{"tool":"bash","call_id":"c","title":"bash: touch x","reason":"ask mode: bash needs approval","body":"touch x","from":null,"grant":null}}'
IFS= read -r line
escaped=$(printf '%s' "$line" | sed 's/"/\\"/g')
printf '{"type":"result","text":"%s"}\n' "$escaped"
"#;

    fn fake(base: &Path) -> PathBuf {
        std::fs::create_dir_all(base).unwrap();
        let exe = base.join("fake-mu");
        mu_testutil::write_executable(&exe, CHILD);
        exe
    }

    async fn run(
        base: &Path,
        answer: Option<&dyn Fn(ApprovalRequest) -> tokio::sync::oneshot::Receiver<ApprovalDecision>>,
    ) -> String {
        run_child_observed(
            &fake(base),
            base,
            &json!({"task": "go"}),
            &CancellationToken::new(),
            |_, _| {},
            |_| {},
            |_| {},
            answer,
        )
        .await
        .text
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_approval_reaches_the_parent_and_the_answer_reaches_the_child() {
        let base = std::env::temp_dir().join(format!("mu-task-approve-{}", uuid::Uuid::new_v4()));
        let seen = std::cell::RefCell::new(Vec::new());
        let answer = |r: ApprovalRequest| {
            seen.borrow_mut().push(r.title.clone());
            let (tx, rx) = tokio::sync::oneshot::channel();
            let _ = tx.send(ApprovalDecision::Allow {
                scope: ApprovalScope::Once,
                note: None,
                patterns: None,
                model: None,
                secret: None,
            });
            rx
        };
        let out = tokio::task::LocalSet::new().run_until(run(&base, Some(&answer))).await;
        assert!(out.contains("\"decision\":\"allow\""), "{out}");
        assert_eq!(*seen.borrow(), ["bash: touch x"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn without_a_forwarder_the_child_is_told_nobody_can_approve() {
        let base = std::env::temp_dir().join(format!("mu-task-approve-{}", uuid::Uuid::new_v4()));
        let out = tokio::task::LocalSet::new().run_until(run(&base, None)).await;
        assert!(out.contains("\"decision\":\"unavailable\""), "{out}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
