//! The subagent child protocol: running a `mu --headless` child and reading its result, and the
//! result of a background command. Jobs and `task` both use it.
use super::cache_fanout::{Member, PromptCacheFanout};
use super::task::depth;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub struct Outcome {
    pub ok: bool,
    /// The final message, or the validated `data` as a fenced JSON block when there is any.
    pub text: String,
    /// Validated result of a task given an `outputSchema`.
    pub data: Option<Value>,
    /// What the child and its own subagents spent, in USD; 0 when it never said.
    pub cost: f64,
}

impl Outcome {
    pub(super) fn failed(text: impl Into<String>) -> Self {
        Self { ok: false, text: text.into(), data: None, cost: 0.0 }
    }
}

/// Characters of a child's result the parent reads inline (omp's `FULL_OUTPUT_THRESHOLD`); past
/// this the head is shown and the whole text goes to an `artifact://` file.
pub const RESULT_PREVIEW_CHARS: usize = 5000;
/// Names the next artifact of the parent session: its number and path.
pub type ArtifactAlloc<'a> = &'a dyn Fn() -> (u32, std::path::PathBuf);

/// What the parent reads of a child's result: `text` itself while it is short, else its head plus a
/// pointer to the whole text. `cwd` scopes the redaction, so a secret the child echoed never lands
/// in the artifact.
pub fn preview_result(text: &str, cwd: &Path, alloc: impl FnOnce() -> (u32, std::path::PathBuf)) -> String {
    let chars = text.chars().count();
    if chars <= RESULT_PREVIEW_CHARS {
        return text.to_string();
    }
    let end = text.char_indices().nth(RESULT_PREVIEW_CHARS).map_or(text.len(), |(i, _)| i);
    let head = &text[..end];
    // Prefer a line boundary, unless the first one is near the top (pretty-printed JSON would
    // preview as a lone `{`).
    let head = match head.rfind('\n') {
        Some(i) if i >= end / 2 => &head[..i],
        _ => head,
    };
    let (id, path) = alloc();
    let saved = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, mu_base::secrets::redact(text, cwd).text))
        .is_ok();
    let lines = text.lines().count();
    let kb = text.len().div_ceil(1024);
    let more = chars - head.chars().count();
    let note = if saved {
        format!("[…{more} more characters; the whole result ({lines} lines, {kb} KB) is at artifact://{id}]")
    } else {
        format!("[…{more} more characters; this result could not be saved]")
    };
    format!("{head}\n\n{note}")
}

/// How long a subagent that was told its time is up has to wrap up before it is cancelled.
pub const TIMEOUT_GRACE: Duration = Duration::from_secs(120);

/// What the parent says to a subagent when its time limit passes.
fn time_up_text(secs: u64) -> String {
    format!(
        "Time limit reached ({secs}s). Stop now and start no new work: reply with your final result from what you have, naming anything unfinished or unverified (call `yield` if this task has an output schema)."
    )
}

/// What a running child takes from its parent besides the task: lines to write to its stdin (steering,
/// as JSON), a time limit and its place among the siblings sharing a prompt-cache head.
#[derive(Default)]
pub struct ChildControl {
    pub steer: Option<UnboundedReceiver<String>>,
    pub timeout: Option<Duration>,
    /// `None` answers a child's claim at once.
    pub fanout: Option<Rc<PromptCacheFanout>>,
}

/// One line of a child's stdout: a progress event, or the final result.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ChildEvent {
    Tool {
        #[serde(default)]
        name: String,
        #[serde(default)]
        summary: String,
    },
    Session {
        #[serde(default)]
        path: String,
    },
    Model {
        #[serde(default)]
        label: String,
    },
    /// A tool call needs approval; the parent answers with an `approval` line on stdin.
    Approve {
        id: u64,
        request: ApprovalRequest,
    },
    /// The child is about to write a shared prompt-cache head; answered with a `cache_go` line.
    #[serde(rename = "cache_claim")]
    CacheClaim {
        key: String,
    },
    /// Whether that write produced output.
    #[serde(rename = "cache_settled")]
    CacheSettled {
        written: bool,
    },
    /// Steering lines that reached the child after its last turn, so nobody read them.
    Dropped {
        #[serde(default)]
        count: u32,
    },
    Result(ChildResult),
}

/// Reads one line into `buf`, newline included, keeping at most `cap` bytes of it. `None` at the
/// end of input; `Some(true)` when the line was longer than `cap`, which is read to its end and
/// dropped (`buf` is then empty).
pub(super) async fn read_line_capped<R: AsyncBufRead + Unpin>(
    r: &mut R,
    buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Option<bool>> {
    let mut dropped = false;
    let mut seen = false;
    loop {
        let chunk = r.fill_buf().await?;
        if chunk.is_empty() {
            break;
        }
        seen = true;
        let (end, used) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (true, i + 1),
            None => (false, chunk.len()),
        };
        if !dropped {
            if buf.len() + used > cap {
                dropped = true;
                buf.clear();
                buf.shrink_to_fit();
            } else {
                buf.extend_from_slice(&chunk[..used]);
            }
        }
        r.consume(used);
        if end {
            break;
        }
    }
    Ok(seen.then_some(dropped))
}

#[derive(Deserialize)]
struct ChildResult {
    #[serde(default, rename = "isError")]
    is_error: bool,
    #[serde(default)]
    text: String,
    data: Option<Value>,
    #[serde(rename = "schemaOk")]
    schema_ok: Option<bool>,
    cost: Option<f64>,
}

/// Runs one `mu --headless` subagent in `cwd`, reporting each tool call to `on_tool(name, summary)`.
/// `cancel` terminates the child's process group.
pub async fn run_child(
    exe: &Path,
    cwd: &Path,
    payload: &Value,
    cancel: &CancellationToken,
    on_tool: impl FnMut(&str, &str),
) -> Outcome {
    run_child_observed(exe, cwd, payload, cancel, on_tool, |_| {}, |_| {}, None).await
}

/// `run_child` that also reports the child's session file to `on_session(path)` as soon as the child
/// has opened it, and its model label to `on_model` (older children never say, so either may not run).
/// `approve` answers the child's approval requests; `None` means nobody can.
#[allow(clippy::too_many_arguments)]
pub async fn run_child_observed(
    exe: &Path,
    cwd: &Path,
    payload: &Value,
    cancel: &CancellationToken,
    on_tool: impl FnMut(&str, &str),
    on_session: impl FnMut(&str),
    on_model: impl FnMut(&str),
    approve: Option<&dyn Fn(ApprovalRequest) -> oneshot::Receiver<ApprovalDecision>>,
) -> Outcome {
    run_child_controlled(exe, cwd, payload, cancel, on_tool, on_session, on_model, approve, ChildControl::default())
        .await
}

/// `run_child_observed` with `control`: lines the parent writes to the child while it runs, and a
/// time limit (the child is told to wrap up, and cancelled `TIMEOUT_GRACE` later).
#[allow(clippy::too_many_arguments)]
pub async fn run_child_controlled(
    exe: &Path,
    cwd: &Path,
    payload: &Value,
    cancel: &CancellationToken,
    mut on_tool: impl FnMut(&str, &str),
    mut on_session: impl FnMut(&str),
    mut on_model: impl FnMut(&str),
    approve: Option<&dyn Fn(ApprovalRequest) -> oneshot::Receiver<ApprovalDecision>>,
    control: ChildControl,
) -> Outcome {
    let (wtx, wrx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let task = payload.to_string();
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--headless")
        .current_dir(cwd)
        .env("MU_TASK_DEPTH", (depth() + 1).to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match mu_base::process::spawn_grouped(&mut cmd, true) {
        Ok(c) => c,
        Err(e) => return Outcome::failed(format!("cannot start subagent: {e}")),
    };
    let pid = child.id().unwrap_or(0) as i32;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let key = mu_common::sealed::subagent_key(exe);
    let mut wrx = wrx;
    let ChildControl { steer, timeout, fanout } = control;
    let member = fanout.map(Member::new);
    let mut claim: Option<Pin<Box<dyn Future<Output = ()> + '_>>> = None;
    let go = || json!({"type": "cache_go"}).to_string();
    tokio::task::spawn_local(async move {
        let mut steer = steer;
        if let Some(key) = key
            && (stdin.write_all(&[0]).await.is_err() || stdin.write_all(key.as_bytes()).await.is_err())
        {
            return;
        }
        let _ = stdin.write_all(task.as_bytes()).await;
        let _ = stdin.write_all(b"\n").await;
        loop {
            let line = tokio::select! {
                l = wrx.recv() => match l {
                    Some(l) => l,
                    None => break,
                },
                // A closed steering channel only switches this arm off.
                s = async {
                    match &mut steer {
                        Some(r) => r.recv().await,
                        None => std::future::pending().await,
                    }
                } => match s {
                    Some(l) => l,
                    None => {
                        steer = None;
                        continue;
                    }
                },
            };
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() {
                break;
            }
        }
        let _ = stdin.shutdown().await;
    });
    let stderr = child.stderr.take().expect("stderr is piped");
    let err_task = tokio::task::spawn_local(async move {
        let mut tail: std::collections::VecDeque<String> = Default::default();
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if tail.len() == 20 {
                tail.pop_front();
            }
            tail.push_back(l);
        }
        tail.into_iter().collect::<Vec<_>>().join("\n")
    });
    let mut source = BufReader::new(child.stdout.take().expect("stdout is piped"));
    let stop = move || tokio::task::spawn_local(mu_base::process::terminate_group(pid));
    let mut stopper: Option<tokio::task::JoinHandle<()>> = None;
    let mut result: Option<ChildResult> = None;
    let mut cancelled = false;
    let mut deadline = timeout.map(|t| tokio::time::Instant::now() + t);
    let (mut timed_out, mut killed, mut dropped) = (false, false, 0u32);
    let mut bad_line: Option<String> = None;
    // Answers already given, so a child that asks again is not asked twice.
    let answers: Rc<RefCell<HashMap<u64, Option<String>>>> = Rc::default();
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        tokio::select! {
            n = read_line_capped(&mut source, &mut line, mu_common::rpc::MAX_LINE) => match n {
                Ok(None) => break,
                Ok(Some(true)) => {
                    bad_line.get_or_insert_with(|| {
                        format!("a line longer than {} MiB was dropped", mu_common::rpc::MAX_LINE >> 20)
                    });
                }
                Ok(Some(false)) => {
                    // Bytes, not `lines()`: a stray invalid UTF-8 byte must not end the read.
                    match serde_json::from_slice::<ChildEvent>(&line) {
                        Ok(ChildEvent::Tool { name, summary }) => on_tool(&name, &summary),
                        Ok(ChildEvent::Session { path }) => on_session(&path),
                        Ok(ChildEvent::Model { label }) => on_model(&label),
                        Ok(ChildEvent::Dropped { count }) => dropped += count,
                        Ok(ChildEvent::Approve { id, request }) => {
                            let known = answers.borrow().get(&id).cloned();
                            match known {
                                Some(Some(answer)) => {
                                    let _ = wtx.send(answer);
                                }
                                Some(None) => {}
                                None => {
                                    answers.borrow_mut().insert(id, None);
                                    let rx = match approve {
                                        Some(f) => f(request),
                                        None => {
                                            let (tx, rx) = oneshot::channel();
                                            let _ = tx.send(ApprovalDecision::Unavailable);
                                            rx
                                        }
                                    };
                                    let (out, answers) = (wtx.clone(), answers.clone());
                                    tokio::task::spawn_local(async move {
                                        let d = rx.await.unwrap_or(ApprovalDecision::Deny { note: None });
                                        let answer = json!({"type": "approval", "id": id, "decision": d}).to_string();
                                        answers.borrow_mut().insert(id, Some(answer.clone()));
                                        let _ = out.send(answer);
                                    });
                                }
                            }
                        }
                        Ok(ChildEvent::Result(r)) => result = Some(r),
                        Ok(ChildEvent::CacheClaim { key }) => match &member {
                            Some(m) => claim = Some(Box::pin(async move { m.claim(&key).await })),
                            None => {
                                let _ = wtx.send(go());
                            }
                        },
                        Ok(ChildEvent::CacheSettled { written }) => {
                            if let Some(m) = &member {
                                m.settle(written);
                            }
                        }
                        Err(_) => {
                            let text = String::from_utf8_lossy(&line);
                            let text = text.trim();
                            if bad_line.is_none() && !text.is_empty() {
                                bad_line = Some(text.chars().take(BAD_LINE_CHARS).collect());
                            }
                        }
                    }
                }
                Err(_) => {
                    // The pipe is broken: stop the child instead of leaving it running unobserved.
                    stopper.get_or_insert_with(&stop);
                    break;
                }
            },
            _ = cancel.cancelled(), if !cancelled => {
                cancelled = true;
                stopper.get_or_insert_with(&stop);
            }
            () = async {
                match &mut claim {
                    Some(c) => c.await,
                    None => std::future::pending().await,
                }
            } => {
                claim = None;
                let _ = wtx.send(go());
            }
            () = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending().await,
                }
            }, if deadline.is_some() && !cancelled => {
                if timed_out {
                    cancelled = true;
                    killed = true;
                    deadline = None;
                    stopper.get_or_insert_with(&stop);
                } else {
                    timed_out = true;
                    let secs = timeout.map_or(0, |t| t.as_secs());
                    let _ = wtx.send(json!({"type": "steer", "urgent": true, "text": time_up_text(secs)}).to_string());
                    deadline = Some(tokio::time::Instant::now() + TIMEOUT_GRACE);
                }
            }
        }
    }
    drop(wtx);
    // Let a sibling take over an unfinished cache write without waiting for child reaping.
    drop(claim);
    if let Some(m) = &member {
        m.settle(false);
    }
    // A child that ignores everything must not hang the parent: bound the wait, then kill.
    if tokio::time::timeout(Duration::from_secs(5), child.wait()).await.is_err() {
        mu_base::process::kill_group(pid, libc::SIGKILL);
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
    }
    if let Some(s) = stopper {
        s.abort();
    }
    // A descendant that inherited stderr can hold it open after the child is gone.
    let err_abort = err_task.abort_handle();
    let stderr_tail = match tokio::time::timeout(Duration::from_secs(2), err_task).await {
        Ok(tail) => tail.unwrap_or_default(),
        Err(_) => {
            err_abort.abort();
            String::new()
        }
    };
    let mut out = outcome(result, payload, cancelled, stderr_tail, bad_line);
    if timed_out {
        let secs = timeout.map_or(0, |t| t.as_secs());
        out.text.push_str(&format!("\n[time limit of {secs}s reached: the subagent was asked to wrap up"));
        out.text.push_str(if killed { " and was cancelled 120 s later]" } else { "]" });
    }
    if dropped > 0 {
        out.text.push_str(&format!(
            "\n[{dropped} message(s) sent with job_send arrived after the subagent had finished and were not read]"
        ));
    }
    out
}

const BAD_LINE_CHARS: usize = 300;

/// What the child's final result, or its lack of one, means to the caller.
fn outcome(
    result: Option<ChildResult>,
    payload: &Value,
    cancelled: bool,
    stderr_tail: String,
    bad_line: Option<String>,
) -> Outcome {
    match result {
        Some(r) => {
            let ok = !r.is_error;
            let text = r.text;
            let cost = r.cost.filter(|c| c.is_finite() && *c > 0.0).unwrap_or(0.0);
            match r.data {
                Some(d) if ok && r.schema_ok != Some(false) => {
                    let pretty = serde_json::to_string_pretty(&d).unwrap_or_else(|_| d.to_string());
                    Outcome { ok: true, text: format!("```json\n{pretty}\n```"), data: Some(d), cost }
                }
                // Asked for typed data and none came back: never pass the free text off as the result.
                None if ok && payload.get("outputSchema").is_some_and(|s| !s.is_null()) => {
                    Outcome { cost, ..Outcome::failed(format!("subagent returned no schema-validated data\n{text}")) }
                }
                _ => Outcome { ok, text, data: None, cost },
            }
        }
        None => Outcome::failed(if cancelled {
            "cancelled".to_string()
        } else if let Some(line) = bad_line {
            format!("subagent sent a line that is not a valid event or result: {line}")
        } else if stderr_tail.is_empty() {
            "subagent exited without a result".to_string()
        } else {
            stderr_tail
        }),
    }
}

/// A background command's finished result: the text the model sees, and how it ended.
pub struct BackgroundResult {
    pub ok: bool,
    pub text: String,
    /// "exit 3", "timed out", "cancelled", …
    pub note: String,
    pub meta: Option<mu_base::tool::BashMeta>,
}

#[cfg(test)]
mod child_line_tests {
    use super::*;

    async fn run(script: &str) -> Outcome {
        let base = std::env::temp_dir().join(format!("mu-child-line-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("fake-mu");
        mu_testutil::write_executable(&exe, script);
        let out = tokio::task::LocalSet::new()
            .run_until(run_child(&exe, &base, &json!({}), &CancellationToken::new(), |_, _| {}))
            .await;
        let _ = std::fs::remove_dir_all(&base);
        out
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_malformed_result_line_is_the_error() {
        let out = run("#!/bin/sh\necho '{\"type\":\"result\",\"isError\":\"nope\",\"text\":\"lost\"}'\n").await;
        assert!(!out.ok);
        assert!(out.text.contains("lost") && out.text.contains("not a valid"), "{}", out.text);
        assert!(!out.text.contains("without a result"), "{}", out.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_childs_cost_reaches_the_outcome() {
        let out = run("#!/bin/sh\necho '{\"type\":\"result\",\"text\":\"fine\",\"cost\":0.25}'\n").await;
        assert!(out.ok && (out.cost - 0.25).abs() < 1e-9, "{}", out.cost);
        let out = run("#!/bin/sh\necho '{\"type\":\"result\",\"text\":\"fine\"}'\n").await;
        assert_eq!(out.cost, 0.0, "an older child never says");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_stray_line_does_not_hide_a_good_result() {
        let out = run("#!/bin/sh\necho 'stray'\necho '{\"type\":\"result\",\"text\":\"fine\"}'\n").await;
        assert!(out.ok && out.text == "fine", "{}", out.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_descendant_holding_stderr_does_not_hold_the_result() {
        let dir = mu_testutil::tmp();
        let pidfile = dir.join("sleeper");
        let out = run(&format!(
            "#!/bin/sh\nsleep 100000 >/dev/null &\necho $! > '{}'\necho '{{\"type\":\"result\",\"text\":\"fine\"}}'\n",
            pidfile.display()
        ))
        .await;
        assert!(out.ok && out.text == "fine", "{}", out.text);
        let sleeper = mu_testutil::pid_in(&pidfile).await;
        let _ = std::process::Command::new("kill").arg(sleeper.to_string()).status();
        mu_testutil::wait_gone(sleeper).await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_line_over_the_cap_is_dropped_and_the_result_after_it_still_counts() {
        let over = mu_common::rpc::MAX_LINE + 1024;
        let out = run(&format!(
            "#!/bin/sh\nhead -c {over} /dev/zero | tr '\\0' a\necho\necho '{{\"type\":\"result\",\"text\":\"fine\"}}'\n"
        ))
        .await;
        assert!(out.ok && out.text == "fine", "{}", out.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn read_line_capped_keeps_lines_up_to_the_cap_and_skips_longer_ones() {
        let mut r = tokio::io::BufReader::with_capacity(4, &b"abc\nabcdefghij\nxy\nlast"[..]);
        let mut buf = Vec::new();
        let mut got = Vec::new();
        loop {
            buf.clear();
            match read_line_capped(&mut r, &mut buf, 5).await.unwrap() {
                None => break,
                Some(dropped) => got.push((dropped, String::from_utf8_lossy(&buf).into_owned())),
            }
        }
        let want = [(false, "abc\n"), (true, ""), (false, "xy\n"), (false, "last")];
        assert_eq!(got, want.map(|(d, s)| (d, s.to_string())));
    }
}

#[cfg(test)]
mod control_tests {
    use super::*;

    /// Reads the task line, then exactly one more, and echoes that as the result text. Never reads
    /// to the end of input: the parent keeps stdin open.
    const ECHO_SECOND_LINE: &str = r#"#!/bin/sh
IFS= read -r task
IFS= read -r line
escaped=$(printf '%s' "$line" | sed 's/"/\\"/g')
printf '{"type":"result","text":"%s"}\n' "$escaped"
"#;

    async fn run(script: &str, control: ChildControl) -> Outcome {
        let base = std::env::temp_dir().join(format!("mu-child-control-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("fake-mu");
        mu_testutil::write_executable(&exe, script);
        let out = tokio::task::LocalSet::new()
            .run_until(run_child_controlled(
                &exe,
                &base,
                &json!({"task": "go"}),
                &CancellationToken::new(),
                |_, _| {},
                |_| {},
                |_| {},
                None,
                control,
            ))
            .await;
        let _ = std::fs::remove_dir_all(&base);
        out
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_childs_cache_claim_is_answered() {
        let script = r#"#!/bin/sh
IFS= read -r task
echo '{"type":"cache_claim","key":"k"}'
IFS= read -r go
echo '{"type":"cache_settled","written":true}'
printf '{"type":"result","text":"%s"}\n' "$(printf '%s' "$go" | sed 's/\\/\\\\/g;s/"/\\"/g')"
"#;
        for fanout in [None, Some(Rc::default())] {
            let out = run(script, ChildControl { fanout, ..ChildControl::default() }).await;
            assert!(out.ok && out.text.contains(r#""type":"cache_go""#), "{}", out.text);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_steer_line_written_by_the_parent_reaches_the_child() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(json!({"type": "steer", "text": "look at b.rs", "urgent": false}).to_string()).unwrap();
        let out = run(ECHO_SECOND_LINE, ChildControl { steer: Some(rx), ..ChildControl::default() }).await;
        assert!(out.ok, "{}", out.text);
        assert!(out.text.contains(r#""type":"steer""#) && out.text.contains("look at b.rs"), "{}", out.text);
        drop(tx);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_closed_steer_channel_does_not_end_the_writer() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        drop(tx);
        let script = "#!/bin/sh\nIFS= read -r task\necho '{\"type\":\"result\",\"text\":\"fine\"}'\n";
        let out = run(script, ChildControl { steer: Some(rx), ..ChildControl::default() }).await;
        assert!(out.ok && out.text == "fine", "{}", out.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dropped_messages_are_reported_after_the_result() {
        let script = "#!/bin/sh\nIFS= read -r task\necho '{\"type\":\"dropped\",\"count\":2}'\necho '{\"type\":\"result\",\"text\":\"done\"}'\n";
        let out = run(script, ChildControl::default()).await;
        assert!(out.ok && out.text.starts_with("done"), "{}", out.text);
        assert!(
            out.text.contains(
                "[2 message(s) sent with job_send arrived after the subagent had finished and were not read]"
            ),
            "{}",
            out.text
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_time_limit_tells_the_child_to_wrap_up() {
        // The child blocks on its second line, which only the time limit supplies.
        let control = ChildControl { timeout: Some(Duration::from_secs(1)), ..ChildControl::default() };
        let out = run(ECHO_SECOND_LINE, control).await;
        assert!(out.ok, "{}", out.text);
        assert!(out.text.contains("Time limit reached (1s)") && out.text.contains(r#""urgent":true"#), "{}", out.text);
        assert!(out.text.ends_with("[time limit of 1s reached: the subagent was asked to wrap up]"), "{}", out.text);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::*;

    /// omp's envelope: a short result as is, a long one as its head plus a pointer to the artifact.
    #[test]
    fn a_long_result_is_previewed_and_saved() {
        let d = std::env::temp_dir().join(format!("mu-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("7.log");
        let alloc = || (7, path.clone());
        let short = "x".repeat(RESULT_PREVIEW_CHARS);
        assert_eq!(preview_result(&short, &d, alloc), short, "a result at the budget is shown whole");

        let long: String = (0..400).map(|i| format!("line {i} of the report\n")).collect();
        let text = preview_result(&long, &d, alloc);
        assert!(text.len() < long.len(), "the preview is shorter");
        assert!(text.contains("the whole result (400 lines"), "{}", text);
        assert!(text.contains("artifact://7"), "{}", text);
        assert!(text.starts_with("line 0 of the report\n"), "the head is a line boundary: {text}");
        assert!(!text.contains("line 399"), "the tail is left to the artifact");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), long, "the artifact holds the whole text");
        std::fs::remove_dir_all(&d).ok();
    }

    /// A secret in a child's result must not reach the artifact the parent is pointed at.
    #[test]
    fn the_artifact_is_redacted() {
        let d = std::env::temp_dir().join(format!("mu-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        mu_base::secrets::register_stored("PREVIEW_TEST_KEY", "Qz9-preview-test-value");
        let path = d.join("8.log");
        let long = format!("{}{}\n", "x".repeat(RESULT_PREVIEW_CHARS), "Qz9-preview-test-value");
        let _ = preview_result(&long, &d, || (8, path.clone()));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("Qz9-preview"), "{saved}");
        assert!(saved.contains("[REDACTED:PREVIEW_TEST_KEY]"), "{saved}");
        std::fs::remove_dir_all(&d).ok();
    }
}
