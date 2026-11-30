//! The five scripted experiments. Each returns whether all of its checks passed.
use crate::prompt;
use crate::report::{Section, UsageRow, usage_rows};
use crate::server::MuServer;
use crate::session::{Session, SessionOpts};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

pub struct Env {
    pub claude: PathBuf,
    pub model: String,
    pub cwd: PathBuf,
    pub out: PathBuf,
    /// Leave `CLAUDE_CODE_DISABLE_ATTACHMENTS` unset.
    pub attachments: bool,
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

async fn open(
    env: &Env,
    label: &str,
    marker: bool,
    tail: &str,
    tweak: impl FnOnce(&mut SessionOpts),
) -> Result<Session> {
    let text = prompt::build(&env.cwd, &env.model, marker, tail)?;
    let file = env.out.join(format!("prompt-{label}.md"));
    std::fs::write(&file, text)?;
    let mut o = SessionOpts::new(label, &env.model, &env.claude, &env.cwd, file);
    o.disable_attachments = !env.attachments;
    tweak(&mut o);
    let server = MuServer::new(&env.cwd);
    Session::start(o, server, &env.out).await
}

/// A failed wait becomes a result with a `spike_error` subtype, so the checks fail instead of the run.
async fn result_or_err(s: &mut Session, limit: u64) -> Value {
    match s.until_result(secs(limit)).await {
        Ok(v) => v,
        Err(e) => json!({"type": "result", "subtype": format!("spike_error: {e}")}),
    }
}

fn result_line(r: &Value) -> String {
    format!(
        "subtype={} stop_reason={} num_turns={} total_cost_usd={} usage={}",
        r["subtype"], r["stop_reason"], r["num_turns"], r["total_cost_usd"], r["usage"]
    )
}

fn meta_keys(meta: &Value) -> String {
    match meta.as_object() {
        Some(o) => format!("{{{}}}", o.keys().cloned().collect::<Vec<_>>().join(",")),
        None => "none".to_string(),
    }
}

fn text_deltas(s: &Session) -> usize {
    s.seen.iter().filter(|(_, v)| v["type"] == "stream_event" && v["event"]["delta"]["type"] == "text_delta").count()
}

pub async fn e1(env: &Env) -> Result<bool> {
    let mut sec = Section::new("E1 protocol and mu tools");
    let mut s = open(env, "e1", true, "", |_| {}).await?;
    s.send_user(
        "Use grep to find where `fn system_prompt` is defined in this repository, then read the 10 lines after it. \
         Run `git log --oneline -1` with bash in the foreground (no async). Use glob to count the `Cargo.toml` \
         files under `crates/`. Reply with the file path, the commit line and the count.",
    );
    let r = result_or_err(&mut s, 300).await;
    let mu = s.init["mcp_servers"].as_array().and_then(|a| a.iter().find(|m| m["name"] == "mu")).cloned();
    sec.line(format!("init.model: {}", s.init["model"]));
    sec.line(format!("init.mcp_servers[mu]: {}", mu.clone().unwrap_or(Value::Null)));
    sec.line(format!("init.tools: {}", s.init["tools"]));
    sec.line(format!("init.capabilities: {}", s.init["capabilities"]));
    let mut per: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut metas = Vec::new();
    for c in s.server.calls.borrow().iter() {
        let e = per.entry(c.name.clone()).or_default();
        e.0 += 1;
        e.1 += c.is_error as usize;
        let k = meta_keys(&c.meta);
        if !metas.contains(&k) {
            metas.push(k);
        }
    }
    sec.line(format!("calls per tool (total, errors): {per:?}"));
    sec.line(format!("distinct `_meta` key sets: {metas:?}"));
    sec.line(format!("text deltas: {}", text_deltas(&s)));
    sec.line(format!("permission asks: {} {}", s.permission_asks.borrow().len(), json!(*s.permission_asks.borrow())));
    sec.line(format!("final text: {}", r["result"]));
    sec.line(format!("result: {}", result_line(&r)));
    let status = mu.as_ref().map(|m| m["status"].to_string()).unwrap_or_default();
    sec.check("mu server connected", status.contains("connected"), format!("status {status}"));
    let served = ["read", "grep", "glob", "bash"]
        .iter()
        .map(|n| (*n, per.get(*n).map(|(t, e)| t.saturating_sub(*e)).unwrap_or(0)))
        .collect::<Vec<_>>();
    sec.check("all four tools served", served.iter().all(|(_, n)| *n >= 1), format!("successful calls {served:?}"));
    sec.check("streamed text", text_deltas(&s) > 0, format!("{} deltas", text_deltas(&s)));
    sec.check("turn succeeded", r["subtype"] == "success", format!("subtype {}", r["subtype"]));
    s.close().await?;
    Ok(sec.finish(&env.out))
}

pub async fn e2(env: &Env) -> Result<bool> {
    let mut sec = Section::new("E2 prompt cache with the dynamic boundary");
    let variants = [("e2-a", true, "a"), ("e2-b", true, "b"), ("e2-c", false, "c"), ("e2-d", false, "d")];
    let mut rows: Vec<(&str, Vec<UsageRow>)> = Vec::new();
    for (label, marker, tag) in variants {
        let mut s = open(env, label, marker, &format!("\n<spike-run>{tag}</spike-run>\n"), |_| {}).await?;
        s.send_user("Reply with exactly: OK");
        let r1 = result_or_err(&mut s, 120).await;
        s.send_user("Reply with exactly: OK again");
        let r2 = result_or_err(&mut s, 120).await;
        sec.line(format!("{label} (marker={marker}) results: {} / {}", r1["subtype"], r2["subtype"]));
        rows.push((label, usage_rows(&s.seen)));
        s.close().await?;
    }
    sec.raw("");
    sec.raw("| session | req# | input | cache_read | cache_creation |");
    sec.raw("|---|---|---|---|---|");
    for (label, rs) in &rows {
        for (i, r) in rs.iter().enumerate() {
            sec.raw(format!("| {label} | {} | {} | {} | {} |", i + 1, r.input, r.cache_read, r.cache_creation));
        }
    }
    sec.raw("");
    let get = |label: &str, req: usize| {
        rows.iter()
            .find(|(l, _)| *l == label)
            .and_then(|(_, rs)| rs.get(req - 1))
            .map(|r| (r.cache_read, r.cache_creation))
    };
    let (a1, a2, b1, d1) = (get("e2-a", 1), get("e2-a", 2), get("e2-b", 1), get("e2-d", 1));
    let b1_read = b1.map(|x| x.0).unwrap_or(0);
    let d1_read = d1.map(|x| x.0).unwrap_or(0);
    let a1_creation = a1.map(|x| x.1).unwrap_or(0);
    sec.check(
        "marker reuses static prefix across sessions",
        b1_read > 0 && b1_read > d1_read,
        format!("b.req1.cache_read={b1_read} d.req1.cache_read={d1_read} a.req1.cache_creation={a1_creation}"),
    );
    let a2_read = a2.map(|x| x.0).unwrap_or(0);
    sec.check(
        "within-session reuse",
        a2.is_some() && a2_read >= a1_creation,
        format!("a.req2.cache_read={a2_read} a.req1.cache_creation={a1_creation}"),
    );
    Ok(sec.finish(&env.out))
}

const P3: &str = "Run these three bash commands one at a time in the foreground (no async), each in its own call, \
    waiting for each result before the next: `sleep 2; echo one`, `sleep 2; echo two`, `sleep 2; echo three`. \
    Then reply with the three outputs.";
const STEER: &str = "Before you finish, also run `echo steered` with bash.";

#[derive(Clone, Copy)]
enum Variant {
    ToolResult,
    Hook,
    Stdin,
}

pub async fn e3(env: &Env) -> Result<bool> {
    let mut sec = Section::new("E3 steering");
    sec.line("steer text: a notice asking for `echo steered`, sent while three 2 s bash calls run");
    for (name, v) in [("result", Variant::ToolResult), ("hook", Variant::Hook), ("stdin", Variant::Stdin)] {
        let check = format!("{name} steers mid-turn");
        match e3_variant(env, name, v, &mut sec).await {
            Ok((pass, detail)) => sec.check(&check, pass, detail),
            Err(e) => sec.check(&check, false, format!("error: {e:#}")),
        }
    }
    Ok(sec.finish(&env.out))
}

async fn e3_variant(env: &Env, name: &str, v: Variant, sec: &mut Section) -> Result<(bool, String)> {
    let notice = format!("<system-notice>The user sent this while you were working: \"{STEER}\"</system-notice>");
    let mut s = open(env, &format!("e3-{name}"), true, "", |_| {}).await?;
    match v {
        Variant::ToolResult => *s.server.append_next.borrow_mut() = Some(format!("\n\n{notice}")),
        Variant::Hook => *s.post_context.borrow_mut() = Some(notice),
        Variant::Stdin => {}
    }
    s.send_user(P3);
    if let Variant::Stdin = v {
        let mut rx = s.server.progress.subscribe();
        tokio::time::timeout(secs(120), rx.wait_for(|p| p.bash_started >= 1)).await??;
        s.send_user(STEER);
    }
    let first = result_or_err(&mut s, 180).await;
    let steered = |s: &Session| {
        s.server.calls.borrow().iter().any(|c| c.name == "bash" && c.args["command"].to_string().contains("steered"))
    };
    let mut late = false;
    if !steered(&s) {
        late = s.until_result(secs(120)).await.is_ok();
    }
    let bash: Vec<(u64, String)> = s
        .server
        .calls
        .borrow()
        .iter()
        .filter(|c| c.name == "bash")
        .map(|c| (c.start_ms, c.args["command"].as_str().unwrap_or("").to_string()))
        .collect();
    let index = bash.iter().position(|(_, c)| c.contains("steered"));
    let first_result_ms = s.result_ms.first().copied().unwrap_or(0);
    let before = index.map(|i| bash[i].0 < first_result_ms).unwrap_or(false);
    sec.line(format!("{name}: first result {}", result_line(&first)));
    sec.line(format!("{name}: bash commands (start_ms, command): {bash:?}"));
    sec.line(format!("{name}: result t_ms: {:?} (waited for a late second result: {late})", s.result_ms));
    sec.line(format!(
        "{name}: steered_index={} started_before_first_result={before} results={}",
        index.map(|i| i.to_string()).unwrap_or("none".into()),
        s.result_ms.len()
    ));
    s.close().await?;
    Ok((before, format!("steered_index={index:?} first_result_ms={first_result_ms}")))
}

pub async fn e4(env: &Env) -> Result<bool> {
    let mut sec = Section::new("E4 interrupt");
    let mut s = open(env, "e4", true, "", |_| {}).await?;
    s.send_user("Run `sleep 30; echo done` with bash in the foreground (no async), then tell me what it printed.");
    let mut rx = s.server.progress.subscribe();
    tokio::time::timeout(secs(120), rx.wait_for(|p| p.bash_started >= 1)).await??;
    tokio::time::sleep(secs(2)).await;
    let t_int = s.t_ms();
    let ack = s.control(json!({"subtype": "interrupt"})).await;
    let r1 = result_or_err(&mut s, 60).await;
    let t_res = s.result_ms.last().copied().unwrap_or(0);
    s.send_user("Reply with exactly: still here");
    let r2 = result_or_err(&mut s, 60).await;
    let (dur, cancelled_by) = {
        let calls = s.server.calls.borrow();
        let c = calls.iter().find(|c| c.name == "bash");
        (c.and_then(|c| c.duration_ms()), c.and_then(|c| c.cancelled_by))
    };
    sec.line(format!(
        "interrupt response: {}",
        ack.as_ref().map(|v| v.to_string()).unwrap_or_else(|e| format!("error {e:#}"))
    ));
    sec.line(format!("bash call duration_ms={dur:?} cancelled_by={cancelled_by:?}"));
    sec.line(format!("t_int={t_int} t_res={t_res} t_res-t_int={}", t_res.saturating_sub(t_int)));
    sec.line(format!("first result: subtype={} stop_reason={}", r1["subtype"], r1["stop_reason"]));
    sec.line(format!(
        "second result: subtype={} stop_reason={} text={}",
        r2["subtype"], r2["stop_reason"], r2["result"]
    ));
    sec.check("interrupt acknowledged", ack.is_ok(), "response received");
    let prompt = t_res > t_int && t_res - t_int < 10_000;
    sec.check("turn ended promptly", prompt, format!("{} ms", t_res as i64 - t_int as i64));
    sec.check(
        "mu tool cancelled",
        dur.is_some_and(|d| d < 10_000),
        format!("duration_ms={dur:?} cancelled_by={cancelled_by:?}"),
    );
    sec.check("session continues", r2["subtype"] == "success", format!("subtype {}", r2["subtype"]));
    s.close().await?;
    Ok(sec.finish(&env.out))
}

fn max_overlap(iv: &[(u64, u64)]) -> usize {
    let mut ev: Vec<(u64, i32)> = iv.iter().flat_map(|(a, b)| [(*a, 1), (*b, -1)]).collect();
    ev.sort();
    let (mut cur, mut max) = (0i32, 0i32);
    for (_, d) in ev {
        cur += d;
        max = max.max(cur);
    }
    max as usize
}

pub async fn e5(env: &Env) -> Result<bool> {
    let mut sec = Section::new("E5 native subagents calling mu tools");
    let agents = json!({"scout": {
        "description": "Read-only researcher for one area of a codebase.",
        "prompt": "You are a scout. Use mcp__mu__bash, mcp__mu__grep, mcp__mu__glob and mcp__mu__read; reply with a two-sentence summary.",
        "tools": ["mcp__mu__read", "mcp__mu__grep", "mcp__mu__glob", "mcp__mu__bash"],
        "model": "inherit",
    }});
    let mut s = open(env, "e5", true, "", |o| {
        o.builtin_tools = "Agent";
        o.allowed.push("Agent".into());
        o.extra_env.push(("CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS".into(), "1".into()));
        o.extra_args.push("--forward-subagent-text".into());
        o.agents = Some(agents);
    })
    .await?;
    s.send_user(
        "Start three scout subagents in parallel, in a single message: one for `crates/mu-tools`, one for \
         `crates/mu-agent`, one for `crates/mu-provider`. Each scout must first run `sleep 3; echo start` with \
         mcp__mu__bash in the foreground (no async), then use grep and read to name the main public type of its \
         crate. Wait for all three, then summarize.",
    );
    let r = result_or_err(&mut s, 600).await;
    let stops = |s: &Session| s.hooks.borrow().iter().filter(|h| h["callback_id"] == "sub_stop").count();
    if stops(&s) < 3 {
        let _ = s.until_result(secs(300)).await;
    }
    let hooks = s.hooks.borrow().clone();
    sec.line(format!("init.tools: {}", s.init["tools"]));
    sec.line(format!("result: {}", result_line(&r)));
    sec.raw("");
    sec.raw("| t_ms | callback | agent_id | agent_type | tool_name | tool_use_id |");
    sec.raw("|---|---|---|---|---|---|");
    for h in &hooks {
        let i = &h["input"];
        sec.raw(format!(
            "| {} | {} | {} | {} | {} | {} |",
            h["t_ms"], h["callback_id"], i["agent_id"], i["agent_type"], i["tool_name"], h["tool_use_id"]
        ));
    }
    let mut agent_ids: Vec<String> = Vec::new();
    for h in hooks.iter().filter(|h| h["callback_id"] == "sub_start") {
        let id = h["input"]["agent_id"].to_string();
        if !agent_ids.contains(&id) {
            agent_ids.push(id);
        }
    }
    sec.raw("");
    sec.line(format!("distinct agent_ids in sub_start: {} {agent_ids:?}", agent_ids.len()));

    let (one, many, none, meta_ids, bash_ok, total) = {
        let calls = s.server.calls.borrow();
        sec.raw("");
        sec.raw("| start_ms | end_ms | name | control request | meta keys | cancelled_by |");
        sec.raw("|---|---|---|---|---|---|");
        for c in calls.iter() {
            sec.raw(format!(
                "| {} | {:?} | {} | {} | {} | {:?} |",
                c.start_ms,
                c.end_ms,
                c.name,
                c.control_request_id,
                meta_keys(&c.meta),
                c.cancelled_by
            ));
        }
        let span = |c: &crate::server::CallRecord| (c.start_ms, c.end_ms.unwrap_or(c.start_ms));
        let all: Vec<_> = calls.iter().map(span).collect();
        let bash: Vec<_> = calls.iter().filter(|c| c.name == "bash").map(span).collect();
        sec.raw("");
        sec.line(format!(
            "max concurrent tools/call: {}; max concurrent bash: {}",
            max_overlap(&all),
            max_overlap(&bash)
        ));

        // Which pre-hook belongs to which call: same tool and arguments, fired earlier, not yet taken.
        let mut pre: Vec<(bool, &Value)> =
            hooks.iter().filter(|h| h["callback_id"] == "pre").map(|h| (false, h)).collect();
        let (mut none, mut one, mut many) = (0, 0, 0);
        let mut by_start: Vec<_> = calls.iter().collect();
        by_start.sort_by_key(|c| c.start_ms);
        for c in &by_start {
            let want = format!("mcp__mu__{}", c.name);
            let cands: Vec<usize> = pre
                .iter()
                .enumerate()
                .filter(|(_, (taken, h))| {
                    !taken
                        && h["input"]["tool_name"] == want.as_str()
                        && h["input"]["tool_input"] == c.args
                        && h["t_ms"].as_u64().unwrap_or(u64::MAX) <= c.start_ms
                })
                .map(|(i, _)| i)
                .collect();
            match cands.len() {
                0 => none += 1,
                1 => one += 1,
                _ => many += 1,
            }
            if let Some(i) = cands.first() {
                pre[*i].0 = true;
            }
        }
        sec.line(format!("calls matched to pre-hooks: exactly one={one}, more than one={many}, none={none}"));
        let meta_ids = !calls.is_empty()
            && calls.iter().all(|c| {
                c.meta.as_object().is_some_and(|o| {
                    o.keys().any(|k| {
                        let k = k.to_lowercase();
                        k.contains("tooluse") || k.contains("tool_use")
                    })
                })
            });
        let sub_meta: Vec<String> = calls.iter().map(|c| meta_keys(&c.meta)).collect();
        sec.line(format!("meta key sets per call: {sub_meta:?}"));
        let bash_ok = calls.iter().filter(|c| c.name == "bash" && !c.is_error).count();
        (one, many, none, meta_ids, bash_ok, calls.len())
    };

    let mut sums: BTreeMap<String, (usize, u64, u64, u64)> = BTreeMap::new();
    for u in usage_rows(&s.seen) {
        let e = sums.entry(u.parent.unwrap_or_else(|| "main".into())).or_default();
        e.0 += 1;
        e.1 += u.input;
        e.2 += u.cache_read;
        e.3 += u.cache_creation;
    }
    sec.raw("");
    sec.raw("| parent_tool_use_id | requests | input | cache_read | cache_creation |");
    sec.raw("|---|---|---|---|---|");
    for (p, (n, i, cr, cc)) in &sums {
        sec.raw(format!("| {p} | {n} | {i} | {cr} | {cc} |"));
    }
    sec.raw("");
    sec.line(format!("result.total_cost_usd: {}", r["total_cost_usd"]));
    sec.check("three subagents started", agent_ids.len() == 3, format!("{} distinct agent_ids", agent_ids.len()));
    sec.check("subagents used mu tools", bash_ok >= 3, format!("{bash_ok} bash calls served"));
    sec.check(
        "calls attributable to agents",
        total > 0 && (one == total || meta_ids),
        format!("one={one} many={many} none={none} of {total}; meta carries tool-use id: {meta_ids}"),
    );
    s.close().await?;
    Ok(sec.finish(&env.out))
}
