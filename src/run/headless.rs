use crate::cli::SchemaMode;
use mu_base::events::{ActionChoice, AgentEvent, Command, retry_notice};
use mu_base::permissions::ApprovalDecision;
use mu_tools::tools::summary;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// What both headless modes fold from the agent's events the same way.
#[derive(Default)]
struct Accum {
    /// The text block in progress.
    buf: String,
    /// The last finished text block.
    last: String,
    cost: f64,
    /// What the `task` calls of this run reported their subagents spent.
    sub_cost: f64,
    /// The last error the run reported.
    failure: Option<String>,
    usage: (u64, u64),
    exited: bool,
}

impl Accum {
    fn fold(&mut self, e: &AgentEvent) {
        match e {
            AgentEvent::Text(t) => self.buf.push_str(t),
            // The provider starts the reply over, so the partial text is not part of the answer.
            AgentEvent::Retry { .. } | AgentEvent::Failover { .. } => {
                self.buf.clear();
                self.last.clear();
            }
            AgentEvent::BlockEnd => {
                if !self.buf.is_empty() {
                    self.last = std::mem::take(&mut self.buf);
                }
            }
            AgentEvent::Status(s) => {
                self.cost = s.cost;
                self.usage = (s.tokens_in, s.tokens_out);
            }
            AgentEvent::ToolEnd { name, output, .. } if name == "task" => {
                let rows = output.details.as_ref().and_then(|d| d["subagents"].as_array());
                self.sub_cost += rows
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["cost"].as_f64())
                    .filter(|c| c.is_finite() && *c > 0.0)
                    .sum::<f64>();
            }
            AgentEvent::Error(s) => self.failure = Some(s.clone()),
            AgentEvent::Exit => self.exited = true,
            _ => {}
        }
    }

    /// This run's own cost plus what its subagents reported.
    fn spent(&self) -> f64 {
        self.cost + self.sub_cost
    }

    /// The final text: a block still open, else the last one that finished.
    fn text(self) -> String {
        if self.buf.is_empty() { self.last } else { self.buf }
    }
}

/// Stops the run once `cost` passes `max`: it cancels the turn and fails the run, once.
fn stop_over_cap(cmd: &UnboundedSender<Command>, max: Option<f64>, cost: f64, capped: &mut bool, code: &mut i32) {
    if let Some(max) = max.filter(|m| cost > *m)
        && !*capped
    {
        *capped = true;
        let _ = cmd.send(Command::Cancel);
        eprintln!("mu: cost cap ${max:.2} exceeded");
        *code = 1;
    }
}

/// `-p`: runs one prompt to completion. Final assistant text goes to stdout, progress to stderr.
/// Each message on `stop` is a request to hand the session over: the first ends the turn at the
/// next boundary (after the running tool, if any), the second cancels the current step. A stopped run
/// exits 3 and prints how to resume. `max_cost` includes completed task calls. With `schema` the answer
/// is the `yield`ed data alone, and a run that ends without a valid one exits 4. Returns the process exit code.
pub async fn print_mode(
    first: Command,
    expect_park: bool,
    cmd: UnboundedSender<Command>,
    mut ev: UnboundedReceiver<AgentEvent>,
    max_cost: Option<f64>,
    schema: Option<SchemaMode>,
    stop: UnboundedReceiver<()>,
) -> i32 {
    let mut stop = Some(stop);
    // A stored plan opens its session once it starts, so a refusal leaves none behind.
    if !matches!(first, Command::StartPlan { .. } | Command::RefinePlan { .. }) {
        let _ = cmd.send(Command::EnsureSession);
    }
    let _ = cmd.send(first);
    // A structured run may need a second prompt, so `Exit` waits for the end of the turn.
    let mut exit_sent = schema.is_none();
    if exit_sent {
        let _ = cmd.send(Command::Exit);
    }
    let mut acc = Accum::default();
    let mut yielded = Yielded::default();
    let mut nudged = false;
    let (mut code, mut capped, mut errored, mut parked) = (0, false, false, false);
    let (mut session, mut stops) = (None::<String>, 0u32);
    let mut skipped = None::<(String, String)>;
    loop {
        let e = tokio::select! {
            e = ev.recv() => match e {
                Some(e) => e,
                None => break,
            },
            s = async {
                match &mut stop {
                    Some(r) => r.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if s.is_none() {
                    stop = None;
                    continue;
                }
                stops += 1;
                if stops == 1 {
                    let _ = cmd.send(Command::Stop);
                    eprintln!("mu: stop requested; stopping at the next boundary");
                } else {
                    let _ = cmd.send(Command::Cancel);
                    eprintln!("mu: stopping now");
                }
                continue;
            }
        };
        acc.fold(&e);
        yielded.fold(&e);
        if matches!(&e, AgentEvent::ToolEnd { name, .. } if name == "task") {
            stop_over_cap(&cmd, max_cost, acc.spent(), &mut capped, &mut code);
        }
        match e {
            AgentEvent::Status(s) => {
                if let Some(p) = session_line(&mut session, s.session_path) {
                    eprintln!("{p}");
                }
                stop_over_cap(&cmd, max_cost, acc.spent(), &mut capped, &mut code);
            }
            AgentEvent::ToolSkipped { id } => skipped = Some((id, String::new())),
            AgentEvent::ToolStart { id, name, args, .. } => match &mut skipped {
                // One line for a call that will not run, printed with its reason at `ToolEnd`.
                Some((sid, head)) if *sid == id => *head = format!("{name} {}", summary(&name, &args)),
                _ => eprintln!("● {name} {}", summary(&name, &args)),
            },
            AgentEvent::ToolEnd { id, output, .. } if skipped.as_ref().is_some_and(|(s, _)| *s == id) => {
                let (_, head) = skipped.take().unwrap_or_default();
                eprintln!("○ {head} (not run: {})", output.text)
            }
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                eprintln!("↻ {}", retry_notice(attempt, max_attempts, delay, &reason))
            }
            AgentEvent::Compacted { before, after } => eprintln!("── compacted {before}→{after} tokens"),
            AgentEvent::Failover { from, to, attempt, total } => {
                eprintln!("{from} unavailable. Partial response abandoned; trying failover {attempt}/{total}: {to}");
            }
            AgentEvent::FailoverEnd { model, success } => {
                if success {
                    eprintln!("Switched session model to {model}");
                } else {
                    eprintln!("Failover stopped; session model remains {model}");
                }
            }
            AgentEvent::Notice(s) => eprintln!("{s}"),
            AgentEvent::Error(s) => {
                eprintln!("{s}");
                code = 1;
            }
            AgentEvent::TurnFailed => errored = true,
            AgentEvent::TurnEnd { aborted } => {
                if aborted && yielded.error_limit.is_none() {
                    code = 1;
                }
                if !exit_sent {
                    if yielded.is_empty() && code == 0 && stops == 0 && !nudged {
                        nudged = true;
                        let _ = cmd.send(Command::Prompt(NUDGE.into()));
                    } else {
                        exit_sent = true;
                        let _ = cmd.send(Command::Exit);
                    }
                }
            }
            AgentEvent::Exit => break,
            // Nobody is there to approve: a plan that reaches review is parked for later.
            AgentEvent::Review { request, reply } => {
                if request.actions.iter().any(|a| a.id == "park") {
                    let _ = reply.send(ActionChoice { id: "park".into(), text: None, model: None });
                }
            }
            // A `-p` run has no one to answer a tool approval.
            AgentEvent::Approve { request, reply } => {
                eprintln!("approval needed: {}", request.title);
                let _ = reply.send(ApprovalDecision::Unavailable);
            }
            AgentEvent::PlanParked { id, path } => {
                eprintln!("plan: {id} · {}", path.display());
                parked = true;
            }
            _ => {}
        }
    }
    let (cost, exited) = (acc.spent(), acc.exited);
    let last = acc.text();
    if !exited {
        eprintln!("mu: agent stopped unexpectedly");
        code = 1;
    }
    if expect_park && !parked && code == 0 && stops == 0 {
        eprintln!("mu: no plan was parked");
        code = 1;
    }
    if max_cost.is_some() {
        eprintln!("mu: cost ${cost:.4}");
    }
    if stops > 0 && exited && !capped && !errored {
        match &session {
            Some(p) => {
                eprintln!("mu: interrupted; resume with: mu {}--resume {p}", mu_session::session::list::profile_flag())
            }
            None => eprintln!("mu: interrupted"),
        }
        return 3;
    }
    if code == 0 {
        match schema {
            None => println!("{}", last.trim_end()),
            Some(mode) => match yielded.result(mode) {
                Ok(data) => println!("{data}"),
                Err(why) => {
                    eprintln!("mu: {why}");
                    code = 4;
                }
            },
        }
    }
    code
}

/// What the run's successful `yield` call submitted.
#[derive(Default)]
struct Yielded {
    turn_started: bool,
    data: Option<serde_json::Value>,
    /// Why `data` does not match the schema, when `yield` took it anyway.
    invalid: Option<String>,
    error: Option<String>,
    error_limit: Option<String>,
}

impl Yielded {
    fn fold(&mut self, e: &AgentEvent) {
        // Resume replays stored tool results before the first live turn starts.
        if matches!(e, AgentEvent::TurnStart) {
            self.turn_started = true;
        }
        if !self.turn_started {
            return;
        }
        let AgentEvent::ToolEnd { name, output, .. } = e else { return };
        let Some(d) = output.details.as_ref().filter(|_| name == "yield") else { return };
        if output.is_error {
            if let Some(reason) = d["yieldErrorLimit"].as_str() {
                self.error_limit = Some(reason.to_owned());
            }
            return;
        }
        match d["status"].as_str() {
            Some("success") => {
                self.data = d.get("data").cloned();
                self.invalid = d["invalid"].as_str().map(str::to_string);
            }
            Some("aborted") => self.error = d["error"].as_str().map(str::to_string),
            _ => {}
        }
    }

    fn is_empty(&self) -> bool {
        self.data.is_none() && self.error.is_none() && self.error_limit.is_none()
    }

    /// The line to print for a `-p --output-schema` run, else why there is none.
    fn result(self, mode: SchemaMode) -> Result<String, String> {
        if let Some(why) = self.error_limit {
            return Err(why);
        }
        match (self.data, self.invalid, self.error) {
            (Some(_), Some(why), _) if mode == SchemaMode::Strict => {
                Err(format!("the result does not match the output schema:\n{why}"))
            }
            (Some(d), why, _) => {
                if let Some(why) = why {
                    eprintln!("mu: warning: the result does not match the output schema:\n{why}");
                }
                Ok(d.to_string())
            }
            (None, _, Some(e)) => Err(e),
            (None, _, None) => Err("the run ended without a yield result".into()),
        }
    }
}

/// The `session:` line for the first status that has a session path; `None` ever after.
fn session_line(seen: &mut Option<String>, path: Option<String>) -> Option<String> {
    if seen.is_some() {
        return None;
    }
    let p = path?;
    *seen = Some(p.clone());
    Some(format!("session: {p}"))
}

/// Asked once when a turn ends without a result and the task has an output schema.
const NUDGE: &str = "You have not submitted a result. Call the `yield` tool now with `data` matching the output schema (or `error` if you cannot).";

pub(super) struct SubagentModel<'a> {
    pub id: String,
    pub selector: Option<&'a str>,
}

impl SubagentModel<'_> {
    fn line(&self) -> serde_json::Value {
        serde_json::json!({"type": "model", "label": crate::cli::select::model_label(self.selector, &self.id)})
    }

    fn report(&mut self, id: String, out: &impl Fn(serde_json::Value)) {
        if id != self.id {
            self.id = id;
            out(self.line());
        }
    }
}

/// `--headless`: one subagent run. NDJSON on stdout: a `model` line first and on model changes,
/// a `session` line when its session file exists, and a `tool` line per call, then one `result`.
/// With `output_schema` the run must end in a successful `yield` call; its validated `data` goes
/// in the result as `data` with `schemaOk: true`, and anything else is an error.
pub(super) async fn subagent_mode(
    prompt: String,
    output_schema: Option<serde_json::Value>,
    model: SubagentModel<'_>,
    cmd: UnboundedSender<Command>,
    ev: UnboundedReceiver<AgentEvent>,
    lines: UnboundedReceiver<String>,
) -> i32 {
    // `lines` are the parent's steering and approval answers, one JSON line each (see `spawn_reader`
    // in `run`); a closed stdin means nobody can answer.
    let (result, code) =
        run_subagent(prompt, output_schema.is_some(), model, cmd, ev, lines, |l| println!("{l}")).await;
    println!("{result}");
    code
}

async fn run_subagent(
    prompt: String,
    structured: bool,
    mut model: SubagentModel<'_>,
    cmd: UnboundedSender<Command>,
    mut ev: UnboundedReceiver<AgentEvent>,
    mut lines: UnboundedReceiver<String>,
    out: impl Fn(serde_json::Value),
) -> (serde_json::Value, i32) {
    use serde_json::json;
    out(model.line());
    let _ = cmd.send(Command::Prompt(prompt.into()));
    // A structured run may need a second prompt, so `Exit` waits for the end of the turn.
    let mut exit_sent = !structured;
    if !structured {
        let _ = cmd.send(Command::Exit);
    }
    let mut acc = Accum::default();
    let (mut is_error, mut session) = (false, None::<String>);
    let mut yielded = Yielded::default();
    let mut nudged = false;
    let mut pending: std::collections::HashMap<u64, tokio::sync::oneshot::Sender<ApprovalDecision>> =
        Default::default();
    let mut next_id: u64 = 0;
    let mut cache_go: Option<tokio::sync::oneshot::Sender<()>> = None;
    let mut stdin_open = true;
    // False once the final turn has ended: a later `steer` line has nobody to read it.
    let mut turn_live = true;
    loop {
        let e = tokio::select! {
            e = ev.recv() => match e {
                Some(e) => e,
                None => break,
            },
            line = lines.recv(), if stdin_open => match line {
                Some(l) => {
                    // `{"type":"steer","text":…,"urgent":bool}`, `{"type":"cache_go"}` and
                    // `{"type":"approval","id":N,"decision":{…}}`; anything else is ignored.
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&l)
                        && v["type"] == "steer"
                    {
                        let input = mu_base::message::UserInput::from(v["text"].as_str().unwrap_or("").to_string());
                        if !turn_live {
                            out(json!({"type": "dropped", "count": 1}));
                        } else if v["urgent"] == true {
                            let _ = cmd.send(Command::Interrupt(input));
                        } else {
                            let _ = cmd.send(Command::Steer(input));
                        }
                    } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&l)
                        && v["type"] == "cache_go"
                    {
                        if let Some(tx) = cache_go.take() {
                            let _ = tx.send(());
                        }
                    } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&l)
                        && v["type"] == "approval"
                        && let Some(id) = v["id"].as_u64()
                        && let Some(tx) = pending.remove(&id)
                        && let Ok(d) = serde_json::from_value::<ApprovalDecision>(v["decision"].clone())
                    {
                        let _ = tx.send(d);
                    }
                    continue;
                }
                None => {
                    stdin_open = false;
                    cache_go = None;
                    for (_, tx) in pending.drain() {
                        let _ = tx.send(ApprovalDecision::Unavailable);
                    }
                    continue;
                }
            },
        };
        acc.fold(&e);
        yielded.fold(&e);
        match e {
            AgentEvent::ToolStart { name, args, .. } => {
                out(json!({"type": "tool", "name": name, "summary": summary(&name, &args)}));
            }
            AgentEvent::Approve { request, reply } => {
                if stdin_open {
                    let id = next_id;
                    next_id += 1;
                    pending.insert(id, reply);
                    out(json!({"type": "approve", "id": id, "request": request}));
                } else {
                    let _ = reply.send(ApprovalDecision::Unavailable);
                }
            }
            AgentEvent::ClaimCacheHead { key, reply } => {
                // Dropping `reply` lets the request proceed when stdin cannot carry a response.
                if stdin_open {
                    cache_go = Some(reply);
                    out(json!({"type": "cache_claim", "key": key}));
                }
            }
            AgentEvent::CacheHeadSettled { written } => out(json!({"type": "cache_settled", "written": written})),
            AgentEvent::Status(s) => {
                if let (Some(p), None) = (&s.session_path, &session) {
                    out(json!({"type": "session", "path": p}));
                }
                session = s.session_path.or(session);
            }
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                eprintln!("{}", retry_notice(attempt, max_attempts, delay, &reason))
            }
            AgentEvent::Failover { from, to, attempt, total } => {
                eprintln!("{from} unavailable. Partial response abandoned; trying failover {attempt}/{total}: {to}");
                model.report(to, &out);
            }
            AgentEvent::FailoverEnd { model: id, success } => {
                if success {
                    eprintln!("Switched session model to {id}");
                } else {
                    eprintln!("Failover stopped; session model remains {id}");
                }
                model.report(id, &out);
            }
            AgentEvent::Notice(s) => eprintln!("{s}"),
            AgentEvent::Error(s) => {
                eprintln!("{s}");
                is_error = true;
                if acc.last.is_empty() {
                    acc.last = s;
                }
            }
            AgentEvent::TurnEnd { aborted } => {
                is_error |= aborted;
                turn_live = false;
                if !exit_sent {
                    if yielded.is_empty() && !is_error && !nudged {
                        nudged = true;
                        turn_live = true;
                        let _ = cmd.send(Command::Prompt(NUDGE.into()));
                    } else {
                        exit_sent = true;
                        let _ = cmd.send(Command::Exit);
                    }
                }
            }
            AgentEvent::QueuedDropped(v) => {
                out(json!({"type": "dropped", "count": v.len()}));
            }
            AgentEvent::Exit => break,
            _ => {}
        }
    }
    if !acc.exited {
        is_error = true;
        if acc.last.is_empty() && acc.buf.is_empty() {
            acc.last = "agent stopped unexpectedly".into();
        }
    }
    let (usage, cost, failure) = (acc.usage, acc.spent(), acc.failure.clone());
    let mut last = acc.text();
    // An error after some output must not hide behind that output.
    if is_error && let Some(f) = failure.filter(|f| !last.contains(f.as_str())) {
        last = format!("{}\n{f}", last.trim_end()).trim_start().to_string();
    }
    let mut result = json!({"type": "result", "text": last.trim_end(), "isError": is_error, "session": session, "usage": {"input": usage.0, "output": usage.1}, "cost": cost});
    if structured {
        match (&yielded.data, &yielded.error) {
            (Some(d), _) => {
                result["data"] = d.clone();
                result["schemaOk"] = true.into();
            }
            (None, Some(e)) => {
                result["isError"] = true.into();
                result["schemaOk"] = false.into();
                result["text"] = e.as_str().into();
            }
            (None, None) => {
                result["isError"] = true.into();
                result["schemaOk"] = false.into();
                let why = if is_error { "the run failed" } else { "the agent finished without calling yield" };
                result["text"] = format!("no valid result submitted: {why}\n{}", last.trim_end()).trim_end().into();
            }
        }
    }
    let code = i32::from(result["isError"] == true);
    (result, code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_agent::agent::Agent;
    use mu_agent::agent::RunConfig;
    use mu_agent::plans;
    use mu_agent::testing::{agent, agent_in, agent_run, assistant, git_repo, results, save_plan_in, yield_call};
    use mu_base::config::Configs;
    use mu_base::message::{Block, StopReason};
    use mu_provider::provider::types::ProviderError;
    use mu_testutil::block_on_local as block;
    use serde_json::json;
    use std::path::Path;
    use tokio::sync::mpsc::unbounded_channel;

    fn initial_model() -> SubagentModel<'static> {
        SubagentModel { id: "a/m".into(), selector: Some("@task:high") }
    }

    #[test]
    fn subagent_without_exit_is_an_error() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (ctx, _crx) = unbounded_channel();
        let (etx, erx) = unbounded_channel();
        drop(etx); // the agent task died before sending Exit
        let (_ltx, lrx) = unbounded_channel();
        assert_eq!(rt.block_on(subagent_mode("x".into(), None, initial_model(), ctx, erx, lrx)), 1);
        let (ctx, _crx) = unbounded_channel();
        let (etx, erx) = unbounded_channel();
        drop(etx);
        let (_stx, srx) = unbounded_channel();
        assert_eq!(rt.block_on(print_mode(Command::Prompt("x".into()), false, ctx, erx, None, None, srx)), 1);
    }

    fn status(cost: f64, path: Option<&str>) -> AgentEvent {
        AgentEvent::Status(mu_base::events::StatusSnapshot {
            cost,
            session_path: path.map(String::from),
            ..Default::default()
        })
    }

    /// Runs `print_mode` over scripted events with `stops` stop requests already queued.
    fn drive(events: Vec<AgentEvent>, stops: usize, max_cost: Option<f64>) -> (i32, Vec<Command>) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (ctx, mut crx) = unbounded_channel();
        let (etx, erx) = unbounded_channel();
        let (stx, srx) = unbounded_channel();
        for _ in 0..stops {
            stx.send(()).unwrap();
        }

        // Events are fed only after a yield, so the queued stops are handled first.
        let code = rt.block_on(async {
            let feeder = async {
                tokio::task::yield_now().await;
                for e in events {
                    etx.send(e).unwrap();
                    tokio::task::yield_now().await;
                }
            };
            let (code, _) =
                tokio::join!(print_mode(Command::Prompt("x".into()), false, ctx, erx, max_cost, None, srx), feeder);
            code
        });
        assert!(matches!(crx.try_recv(), Ok(Command::EnsureSession)));
        let controls = std::iter::from_fn(|| crx.try_recv().ok())
            .filter(|c| matches!(c, Command::Stop | Command::Cancel))
            .collect();
        (code, controls)
    }

    #[test]
    fn a_stopped_run_exits_3_and_sets_the_flag() {
        let ev = vec![status(0.0, Some("/s/a_b.jsonl")), status(0.0, Some("/s/a_b.jsonl")), AgentEvent::Exit];
        let (code, controls) = drive(ev, 1, None);
        assert_eq!(code, 3);
        assert!(matches!(controls.as_slice(), [Command::Stop]));
    }

    #[test]
    fn a_second_stop_cancels() {
        let (code, controls) = drive(vec![AgentEvent::TurnEnd { aborted: true }, AgentEvent::Exit], 2, None);
        assert_eq!(code, 3);
        assert!(matches!(controls.as_slice(), [Command::Stop, Command::Cancel]));
    }

    #[test]
    fn the_cost_cap_wins_over_a_stop() {
        let ev = vec![status(5.0, Some("/s/a_b.jsonl")), AgentEvent::Exit];
        assert_eq!(drive(ev, 1, Some(1.0)).0, 1);
    }

    #[test]
    fn a_plan_run_parks_the_review_and_needs_a_parked_plan() {
        let run = |events: Vec<AgentEvent>, expect_park: bool| {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let (ctx, _crx) = unbounded_channel();
            let (etx, erx) = unbounded_channel();
            let (_stx, srx) = unbounded_channel();
            for e in events {
                etx.send(e).unwrap();
            }
            let first = Command::Mode { name: "plan".into(), prompt: None };
            rt.block_on(print_mode(first, expect_park, ctx, erx, None, None, srx))
        };
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let action = |id: &str| mu_base::events::ActionSpec {
            id: id.into(),
            label: id.into(),
            disabled: false,
            input: mu_base::events::ActionInput::None,
            keeps_context: false,
            approves: false,
        };
        let request = mu_base::events::ReviewRequest {
            header: "Plan review".into(),
            title: "T".into(),
            uri: Some("local://t-plan.md".into()),
            file: None,
            content: String::new(),
            note: None,
            actions: vec![action("execute"), action("park")],
            default: 0,
            models: false,
            cancel_turn: true,
            cancel_notice: String::new(),
        };
        let review = AgentEvent::Review { request: request.clone(), reply: tx };
        assert_eq!(run(vec![review, AgentEvent::Exit], true), 1, "nothing was parked");
        assert_eq!(rx.try_recv().unwrap().id, "park");
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let no_park = mu_base::events::ReviewRequest { actions: vec![action("execute")], ..request };
        run(vec![AgentEvent::Review { request: no_park, reply: tx }, AgentEvent::Exit], true);
        assert!(rx.try_recv().is_err(), "without a park action the review is dropped");
        let parked = AgentEvent::PlanParked { id: "t".into(), path: "/p/t.md".into() };
        assert_eq!(run(vec![parked, AgentEvent::Exit], true), 0);
        assert_eq!(run(vec![AgentEvent::Exit], false), 0);
    }

    #[test]
    fn a_fanned_out_child_sends_its_first_request_on_the_parents_word() {
        block(async {
            let replies =
                ["first", "second"].map(|t| Ok(assistant(vec![Block::Text { text: t.into() }], StopReason::Stop)));
            let run = RunConfig { subagent: true, prompt_cache_fanout: true, ..Default::default() };
            let (mut a, ev) = agent_run(replies.into(), Configs::default(), run);
            *a.providers().scripted_head_key.borrow_mut() = Some("head-1".into());
            let (cmd_tx, mut crx) = unbounded_channel();
            let (line_tx, lines) = unbounded_channel();
            let lines_out = std::cell::RefCell::new(Vec::new());
            let out = |v: serde_json::Value| {
                if v["type"] == "cache_claim" {
                    line_tx.send(json!({"type": "cache_go"}).to_string()).unwrap();
                }
                lines_out.borrow_mut().push(v);
            };
            let agent_side = async {
                while let Some(c) = crx.recv().await {
                    match c {
                        Command::Prompt(t) => {
                            a.turn(Some(t)).await;
                            a.turn(Some("again".into())).await;
                        }
                        Command::Exit => {
                            a.emit(AgentEvent::Exit);
                            break;
                        }
                        _ => {}
                    }
                }
            };
            let run = run_subagent("go".into(), false, initial_model(), cmd_tx, ev, lines, out);
            let ((), (result, code)) = tokio::join!(agent_side, run);
            assert_eq!((code, result["text"].as_str()), (0, Some("second")), "{result}");
            let seen: Vec<_> = lines_out
                .borrow()
                .iter()
                .filter(|v| v["type"].as_str().is_some_and(|t| t.starts_with("cache_")))
                .cloned()
                .collect();
            assert_eq!(
                seen,
                [json!({"type": "cache_claim", "key": "head-1"}), json!({"type": "cache_settled", "written": true})]
            );
        });
    }

    #[test]
    fn a_retry_discards_the_partial_reply() {
        let mut acc = Accum::default();
        acc.fold(&AgentEvent::Text("partial".into()));
        acc.fold(&AgentEvent::Retry {
            attempt: 1,
            max_attempts: 5,
            delay: std::time::Duration::ZERO,
            reason: "slow down".into(),
        });
        acc.fold(&AgentEvent::Text("full".into()));
        acc.fold(&AgentEvent::BlockEnd);
        assert_eq!(acc.text(), "full");
    }

    #[test]
    fn failover_discards_all_partial_answer_blocks() {
        let mut acc = Accum::default();
        acc.fold(&AgentEvent::Text("partial block".into()));
        acc.fold(&AgentEvent::BlockEnd);
        acc.fold(&AgentEvent::Text("more partial".into()));
        acc.fold(&AgentEvent::Failover { from: "a/m".into(), to: "b/m".into(), attempt: 1, total: 1 });
        acc.fold(&AgentEvent::Text("replacement".into()));
        acc.fold(&AgentEvent::BlockEnd);
        assert_eq!(acc.text(), "replacement");
    }

    #[test]
    fn a_failed_subagent_failover_restores_the_session_model() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (ctx, _crx) = unbounded_channel();
        let (etx, erx) = unbounded_channel();
        let (_ltx, lrx) = unbounded_channel();
        for e in [
            AgentEvent::Failover { from: "a/m".into(), to: "b/m".into(), attempt: 1, total: 2 },
            AgentEvent::Failover { from: "b/m".into(), to: "c/m".into(), attempt: 2, total: 2 },
            AgentEvent::FailoverEnd { model: "a/m".into(), success: false },
            AgentEvent::TurnEnd { aborted: true },
            AgentEvent::Exit,
        ] {
            etx.send(e).unwrap();
        }
        let lines = std::cell::RefCell::new(Vec::new());
        let (_, code) = rt
            .block_on(run_subagent("x".into(), false, initial_model(), ctx, erx, lrx, |l| lines.borrow_mut().push(l)));
        assert_eq!(code, 1);
        assert_eq!(
            lines.into_inner(),
            ["task · a/m", "task · b/m", "task · c/m", "task · a/m"]
                .map(|label| json!({"type": "model", "label": label}))
        );
    }

    #[test]
    fn the_session_line_is_printed_once() {
        let mut seen = None;
        assert_eq!(session_line(&mut seen, None), None);
        assert_eq!(session_line(&mut seen, Some("/s/a.jsonl".into())).as_deref(), Some("session: /s/a.jsonl"));
        assert_eq!(session_line(&mut seen, Some("/s/a.jsonl".into())), None);
        assert_eq!(session_line(&mut seen, Some("/s/b.jsonl".into())), None);
    }

    fn task_end(costs: &[f64]) -> AgentEvent {
        let rows: Vec<_> = costs.iter().map(|c| json!({"name": "n", "cost": c})).collect();
        let mut output = mu_base::tool::ToolOutput::ok("done");
        output.details = Some(json!({"subagents": rows}));
        AgentEvent::ToolEnd { id: "t".into(), name: "task".into(), output }
    }

    #[test]
    fn what_task_subagents_spent_counts_toward_the_cap() {
        let ev = || vec![status(0.1, Some("/s/a_b.jsonl")), task_end(&[0.6, 0.7]), AgentEvent::Exit];
        assert_eq!(drive(ev(), 0, Some(1.0)).0, 1, "own 0.1 + children 1.3 is over");
        assert_eq!(drive(ev(), 0, Some(2.0)).0, 0);
    }

    #[test]
    fn a_subagent_reports_its_own_and_its_childrens_cost() {
        let (r, _, _) = run(false, vec![status(0.25, None), task_end(&[0.5, 0.25]), AgentEvent::Exit]);
        assert_eq!(r["cost"], json!(1.0));
    }

    #[test]
    fn a_failure_after_some_output_is_in_the_result_text() {
        let events = vec![
            AgentEvent::Text("I will start by reading.".into()),
            AgentEvent::BlockEnd,
            AgentEvent::Error("HTTP 404: Unknown model: a/b".into()),
            AgentEvent::TurnFailed,
            AgentEvent::Exit,
        ];
        let (r, code, _) = run(false, events);
        assert_eq!(code, 1);
        let text = r["text"].as_str().unwrap();
        assert!(text.contains("I will start") && text.contains("Unknown model: a/b"), "{text}");
    }

    #[test]
    fn a_non_fatal_error_does_not_suppress_exit_3() {
        let ev = vec![
            status(0.0, None),
            AgentEvent::Error("[output truncated: max_tokens reached]".into()),
            AgentEvent::Exit,
        ];
        assert_eq!(drive(ev, 1, None).0, 3);
    }

    #[test]
    fn a_fatal_error_beats_a_stop() {
        let ev =
            vec![status(0.0, None), AgentEvent::Error("error: boom".into()), AgentEvent::TurnFailed, AgentEvent::Exit];
        assert_eq!(drive(ev, 1, None).0, 1);
    }

    fn run(structured: bool, events: Vec<AgentEvent>) -> (serde_json::Value, i32, Vec<Command>) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (ctx, mut crx) = unbounded_channel();
        let (etx, erx) = unbounded_channel();
        for e in events {
            etx.send(e).unwrap();
        }
        let (_line_tx, line_rx) = unbounded_channel();
        let (r, code) = rt.block_on(run_subagent("x".into(), structured, initial_model(), ctx, erx, line_rx, |_| {}));
        let mut cmds = Vec::new();
        while let Ok(c) = crx.try_recv() {
            cmds.push(c);
        }
        (r, code, cmds)
    }

    /// A `steer` line from the parent steers the run (`urgent` interrupts it); one that arrives after
    /// the last turn has nobody to read it, and the parent is told.
    #[test]
    fn steer_lines_reach_the_agent_and_a_late_one_is_reported_dropped() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let lines = std::cell::RefCell::new(Vec::new());
        rt.block_on(async {
            let (ctx, mut crx) = unbounded_channel();
            let (etx, erx) = unbounded_channel();
            let (ltx, lrx) = unbounded_channel();
            let sub = run_subagent("x".into(), false, initial_model(), ctx, erx, lrx, |l| lines.borrow_mut().push(l));
            let feed = async {
                ltx.send(json!({"type": "steer", "text": "a", "urgent": false}).to_string()).unwrap();
                ltx.send(json!({"type": "steer", "text": "b", "urgent": true}).to_string()).unwrap();
                let mut cmds = Vec::new();
                for _ in 0..4 {
                    cmds.push(crx.recv().await.unwrap());
                }
                assert!(matches!(&cmds[0], Command::Prompt(_)) && matches!(&cmds[1], Command::Exit));
                assert!(matches!(&cmds[2], Command::Steer(i) if i.text == "a"));
                assert!(matches!(&cmds[3], Command::Interrupt(i) if i.text == "b"));
                etx.send(AgentEvent::TurnEnd { aborted: false }).unwrap();
                for _ in 0..5 {
                    tokio::task::yield_now().await;
                }
                ltx.send(json!({"type": "steer", "text": "late"}).to_string()).unwrap();
                for _ in 0..5 {
                    tokio::task::yield_now().await;
                }
                etx.send(AgentEvent::QueuedDropped(vec!["x".to_string().into(), "y".to_string().into()])).unwrap();
                etx.send(AgentEvent::Exit).unwrap();
            };
            let _ = tokio::join!(sub, feed);
        });
        let dropped: Vec<serde_json::Value> =
            lines.into_inner().into_iter().filter(|l| l["type"] == "dropped").collect();
        assert_eq!(
            dropped,
            [json!({"type": "dropped", "count": 1}), json!({"type": "dropped", "count": 2})],
            "the late line, then what the agent itself dropped"
        );
    }

    #[test]
    fn the_session_line_is_emitted_once_when_the_session_first_appears() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (ctx, _crx) = unbounded_channel();
        let (etx, erx) = unbounded_channel();
        for e in [
            status(0.0, None),
            status(0.0, Some("/s/a.jsonl")),
            AgentEvent::ToolStart {
                id: "1".into(),
                name: "read".into(),
                args: serde_json::json!({"path": "x"}),
                builtin: true,
            },
            status(0.1, Some("/s/a.jsonl")),
            AgentEvent::Exit,
        ] {
            etx.send(e).unwrap();
        }
        let lines = std::cell::RefCell::new(Vec::new());
        let (_line_tx, line_rx) = unbounded_channel();
        rt.block_on(run_subagent("x".into(), false, initial_model(), ctx, erx, line_rx, |l| {
            lines.borrow_mut().push(l)
        }));
        let lines = lines.into_inner();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines[0], json!({"type": "model", "label": "task · a/m"}));
        assert_eq!(lines[1], json!({"type": "session", "path": "/s/a.jsonl"}));
        assert_eq!(lines[2]["type"], "tool");
    }

    #[test]
    fn structured_run_without_yield_is_nudged_once_then_fails() {
        let (r, code, cmds) = run(
            true,
            vec![
                AgentEvent::Text("prose".into()),
                AgentEvent::TurnEnd { aborted: false },
                AgentEvent::TurnEnd { aborted: false },
                AgentEvent::Exit,
            ],
        );
        assert_eq!((code, &r["schemaOk"], &r["isError"]), (1, &false.into(), &true.into()));
        assert!(r["data"].is_null() && r["text"].as_str().unwrap().starts_with("no valid result submitted"));
        // Prompt, one nudge, then Exit.
        assert!(matches!(cmds.as_slice(), [Command::Prompt(_), Command::Prompt(_), Command::Exit]));
    }

    #[test]
    fn plain_run_has_no_data_fields_and_exits_immediately() {
        let (r, code, cmds) = run(false, vec![AgentEvent::Text("hi".into()), AgentEvent::Exit]);
        assert_eq!((code, r["text"].as_str()), (0, Some("hi")));
        assert!(r.get("data").is_none() && r.get("schemaOk").is_none());
        assert!(matches!(cmds.as_slice(), [Command::Prompt(_), Command::Exit]));
    }

    /// Runs `a` as a `--headless` child would be driven: `run_subagent` on one side, the agent loop on the other.
    async fn drive_subagent(
        a: &mut Agent,
        rx: UnboundedReceiver<AgentEvent>,
        structured: bool,
    ) -> (serde_json::Value, i32) {
        let (ctx, mut crx) = tokio::sync::mpsc::unbounded_channel();
        let agent_side = async {
            while let Some(c) = crx.recv().await {
                match c {
                    Command::Prompt(t) => a.turn(Some(t)).await,
                    Command::Exit => {
                        a.emit(AgentEvent::Exit);
                        break;
                    }
                    _ => {}
                }
            }
        };
        let (_line_tx, line_rx) = unbounded_channel();
        let (_, r) =
            tokio::join!(agent_side, run_subagent("go".into(), structured, initial_model(), ctx, rx, line_rx, |_| {}));
        r
    }

    #[test]
    fn structured_subagent_retries_invalid_yield_and_returns_data() {
        mu_testutil::home();
        block(async {
            let script = vec![
                Ok(assistant(vec![yield_call("y1", json!({"data":{"n":"x"}}))], StopReason::ToolUse)),
                Ok(assistant(vec![yield_call("y2", json!({"data":{"n":2.0}}))], StopReason::ToolUse)),
                Err(ProviderError::Fatal("requested after a successful yield".into())),
            ];
            // `yield` must still be allowed
            let (mut a, rx) = agent_run(
                script,
                Configs::default(),
                RunConfig { allow: Some(vec!["read".into()]), ..Default::default() },
            );
            a.set_output_schema(Some(json!({"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}})));
            let (r, code) = drive_subagent(&mut a, rx, true).await;
            assert_eq!((code, &r["schemaOk"], &r["data"]), (0, &true.into(), &json!({"n":2})), "{r}");
            assert_eq!(a.providers().scripted.borrow().len(), 1, "no request after a successful yield");
            let res = results(&a);
            assert_eq!(res.len(), 2, "{res:?}");
            assert!(res[0].0 && res[0].1.contains("does not match the output schema") && res[0].1.contains("$.n"));
            assert!(!res[1].0 && res[1].1.contains("Result submitted"), "{:?}", res[1]);
        });
    }

    #[test]
    fn structured_subagent_ends_after_a_yielded_error() {
        mu_testutil::home();
        block(async {
            let script = vec![
                Ok(assistant(vec![yield_call("y1", json!({"error":"cannot"}))], StopReason::ToolUse)),
                Err(ProviderError::Fatal("requested after a successful yield".into())),
            ];
            let (mut a, rx) = agent(script);
            a.set_output_schema(Some(json!({"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}})));
            let (r, code) = drive_subagent(&mut a, rx, true).await;
            assert_eq!((code, r["text"].as_str(), &r["schemaOk"]), (1, Some("cannot"), &false.into()), "{r}");
            assert_eq!(a.providers().scripted.borrow().len(), 1);
        });
    }

    #[test]
    fn structured_subagent_fails_instead_of_hanging_when_the_session_cannot_be_created() {
        let home = mu_testutil::home();
        block(async {
            let cwd = std::env::temp_dir().join(format!("mu-nosess-{}", uuid::Uuid::new_v4()));
            let dir = mu_common::paths::session_dir(&cwd);
            std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
            std::fs::write(&dir, "not a directory").unwrap(); // create_dir_all now fails
            assert!(dir.starts_with(home));
            let (mut a, rx) = agent_in(vec![], Configs::default(), RunConfig::default(), cwd);
            a.set_output_schema(Some(json!({"type":"object"})));
            let r = tokio::time::timeout(std::time::Duration::from_secs(10), drive_subagent(&mut a, rx, true)).await;
            let (r, code) = r.expect("the run hung");
            assert_eq!((code, &r["isError"]), (1, &true.into()), "{r}");
        });
    }

    /// Runs `first` through `print_mode` against a fresh git repo; returns the exit code and the session file count.
    async fn headless_refusal(first: Command, prep: impl FnOnce(&Path, &plans::Store)) -> (i32, usize) {
        let cwd = git_repo();
        let (a, rx) = agent_in(vec![], Configs::default(), RunConfig::default(), cwd.clone());
        let store = save_plan_in(&cwd, &["a.txt"]).await;
        prep(&cwd, &store);
        let (tx, crx) = tokio::sync::mpsc::unbounded_channel();
        let (_stop, srx) = tokio::sync::mpsc::unbounded_channel();
        let (_, code) =
            futures_util::future::join(Box::pin(a.run(crx)), print_mode(first, false, tx, rx, None, None, srx)).await;
        let n = std::fs::read_dir(mu_common::paths::session_dir(&cwd)).map_or(0, |d| d.count());
        (code, n)
    }

    #[test]
    fn a_refused_headless_plan_creates_no_session() {
        let keep = || mu_base::events::ModeAction::Keep { model: None };
        block(async {
            let stale = Command::StartPlan { id: "t".into(), decision: keep(), anyway: false };
            let r = headless_refusal(stale, |cwd, _| std::fs::write(cwd.join("a.txt"), "two\n").unwrap()).await;
            assert_eq!(r, (1, 0), "stale");
            let missing = Command::StartPlan { id: "nope".into(), decision: keep(), anyway: false };
            assert_eq!(headless_refusal(missing, |_, _| {}).await, (1, 0), "not found");
            let dropped = Command::StartPlan { id: "t".into(), decision: keep(), anyway: false };
            assert_eq!(headless_refusal(dropped, |_, s| s.drop("t").unwrap()).await, (1, 0), "not pending");
            let refine = Command::RefinePlan { id: "nope".into(), text: None };
            assert_eq!(headless_refusal(refine, |_, _| {}).await, (1, 0), "refine not found");
        });
    }
}
