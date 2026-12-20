//! The GUI's streaming source. Each remote owns its transport and only a successful list proves absence.

use super::{ANSWER_TIMEOUT, capability, row};
use crate::adapter::{Adapter, AgentInfo, kill_group, parse_list};
use crate::config::{Config, Remote};
use anyhow::{Context, Result, ensure};
use notify::{EventKind, RecursiveMode, Watcher};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::pending;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout_at};
use tokio_util::sync::CancellationToken;

fn trusted(cfg: Config, name: Option<&str>) -> BTreeMap<String, Remote> {
    cfg.remote.into_iter().filter(|(n, r)| r.trusted && name.is_none_or(|name| name == n)).collect()
}

pub(super) fn run(cfg: Config, name: Option<&str>, exe: &Path) -> Result<i32> {
    let desired = trusted(cfg, name);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(serve(desired, name, exe))?;
    Ok(0)
}

fn input() -> Result<mpsc::Receiver<()>> {
    let (tx, rx) = mpsc::channel(1);
    std::thread::Builder::new().name("rows-stdin".into()).spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if line == "refresh" && tx.blocking_send(()).is_err() {
                break;
            }
        }
    })?;
    Ok(rx)
}

struct Active {
    config: Remote,
    refresh: mpsc::Sender<Refresh>,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

struct Refresh {
    deadline: Instant,
    done: oneshot::Sender<()>,
}

fn config_changes() -> (Option<notify::RecommendedWatcher>, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel(1);
    let paths = std::iter::once(crate::paths::config_file())
        .chain(crate::paths::profile_config_file())
        .filter_map(|path| std::path::absolute(path).ok())
        .collect::<Vec<_>>();
    let names = paths.iter().filter_map(|path| path.file_name().map(ToOwned::to_owned)).collect::<Vec<_>>();
    let mut watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        if ev.is_err()
            || ev.is_ok_and(|event| {
                event.need_rescan()
                    || !matches!(event.kind, EventKind::Access(_))
                        && event.paths.iter().any(|p| p.file_name().is_some_and(|name| names.iter().any(|n| n == name)))
            })
        {
            let _ = tx.try_send(());
        }
    })
    .ok();
    if let Some(w) = &mut watcher {
        for path in &paths {
            if let Some(parent) = path.parent() {
                let _ = w.watch(parent, RecursiveMode::NonRecursive);
            }
        }
    }
    (watcher, rx)
}

async fn serve(mut desired: BTreeMap<String, Remote>, name: Option<&str>, exe: &Path) -> Result<()> {
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut input = input()?;
    let stop = CancellationToken::new();
    let (_watcher, mut changes) = config_changes();
    if desired.is_empty() {
        emit(&stop, json!({"watch": 1, "empty": true}));
    }
    let mut tick = interval(Duration::from_secs(30));
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.tick().await;
    let mut running: BTreeMap<String, Active> = BTreeMap::new();
    let mut refresh_all = false;
    let mut replies = JoinSet::new();
    'serve: loop {
        for (remote, active) in std::mem::take(&mut running) {
            if desired.get(&remote) == Some(&active.config) {
                desired.remove(&remote);
                running.insert(remote, active);
            } else {
                active.stop.cancel();
                let _ = active.task.await;
                // A failed reset withdraws the target without establishing that its agents stopped.
                emit(&stop, frame(&remote, true, Vec::new(), Vec::new(), &failed(&remote), false));
            }
        }
        for (remote, config) in std::mem::take(&mut desired) {
            let Ok(adapter) = Adapter::from_config(&remote, &config) else { continue };
            let (refresh, requests) = mpsc::channel(1);
            let cancel = stop.child_token();
            let key = config.state_key.is_some().then(|| adapter.state_key_path());
            let writer = stop.clone();
            let child_cancel = cancel.clone();
            let exe = exe.to_owned();
            let task = tokio::spawn(async move {
                let mut listing = Listing {
                    adapter: &adapter,
                    exe: &exe,
                    key: key.as_deref(),
                    writer: &writer,
                    rows: BTreeMap::new(),
                    target: None,
                    listed: false,
                };
                discover(&mut listing, requests, child_cancel).await;
            });
            running.insert(remote, Active { config, refresh, stop: cancel, task });
        }
        loop {
            if refresh_all && replies.is_empty() {
                refresh_all = false;
                let deadline = Instant::now() + ANSWER_TIMEOUT;
                for active in running.values() {
                    let (done, reply) = oneshot::channel();
                    if active.refresh.try_send(Refresh { deadline, done }).is_ok() {
                        replies.spawn(async move {
                            let _ = reply.await;
                        });
                    }
                }
                if replies.is_empty() {
                    refreshed(&stop);
                }
            }
            tokio::select! {
                () = stop.cancelled() => break 'serve,
                _ = term.recv() => break 'serve,
                _ = interrupt.recv() => break 'serve,
                request = input.recv() => {
                    if request.is_none() { break 'serve; }
                    refresh_all = true;
                    break;
                }
                Some(()) = changes.recv() => break,
                _ = tick.tick() => break,
                Some(_) = replies.join_next(), if !replies.is_empty() => {
                    if replies.is_empty() {
                        refreshed(&stop);
                    }
                }
            }
        }
        // If a file can no longer be read or parsed, don't carry on talking to previously trusted hosts.
        desired = trusted(Config::load().unwrap_or_default(), name);
    }
    stop.cancel();
    for active in running.into_values() {
        let _ = active.task.await;
    }
    Ok(())
}

fn refreshed(stop: &CancellationToken) {
    emit(stop, json!({"watch": 1, "refresh": true}));
}

fn frame(remote: &str, reset: bool, upsert: Vec<Value>, removed: Vec<String>, target: &Value, refresh: bool) -> Value {
    let mut value =
        json!({"watch": 1, "remote": remote, "reset": reset, "upsert": upsert, "removed": removed, "target": target});
    if refresh {
        value["refresh"] = Value::Bool(true);
    }
    value
}

fn failed(remote: &str) -> Value {
    json!({"remote": remote, "list_failed": true})
}

fn emit(stop: &CancellationToken, line: Value) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        stop.cancel();
    }
}

#[derive(Deserialize)]
struct Difference {
    reset: bool,
    upsert: Vec<AgentInfo>,
    removed: Vec<String>,
    #[serde(default)]
    refresh: bool,
}

impl Difference {
    fn parse(line: &str, initial: bool) -> Result<Self> {
        let diff: Self = serde_json::from_str(line)?;
        ensure!(!initial || diff.reset, "expected initial reset");
        ensure!(diff.upsert.iter().all(|a| !a.id.is_empty()) && diff.removed.iter().all(|id| !id.is_empty()), "no id");
        Ok(diff)
    }
}

struct Listing<'a> {
    adapter: &'a Adapter,
    exe: &'a Path,
    key: Option<&'a Path>,
    writer: &'a CancellationToken,
    rows: BTreeMap<String, Value>,
    target: Option<Value>,
    listed: bool,
}

impl Listing<'_> {
    fn update(&mut self, diff: Difference) -> bool {
        let remote = self.adapter.name();
        let next: BTreeMap<_, _> = diff
            .upsert
            .into_iter()
            .filter(|a| a.is_agent())
            .map(|a| (a.id.clone(), row(remote, self.exe, &a, self.key)))
            .collect();
        let missing: Vec<_> = if diff.reset {
            self.rows.keys().filter(|id| !next.contains_key(*id)).cloned().collect()
        } else {
            diff.removed
        };
        let removed: Vec<_> =
            missing.into_iter().filter(|id| !next.contains_key(id) && self.rows.remove(id).is_some()).collect();
        let mut upsert = Vec::new();
        for (id, value) in next {
            if self.rows.get(&id) != Some(&value) {
                upsert.push(value.clone());
                self.rows.insert(id, value);
            }
        }
        let stale = self.rows.values().filter(|row| row["stale"] == true).count();
        let target = capability(remote, self.exe, self.adapter, stale);
        let reset = !std::mem::replace(&mut self.listed, true);
        let changed = reset || !upsert.is_empty() || !removed.is_empty() || self.target.as_ref() != Some(&target);
        if changed || diff.refresh {
            emit(self.writer, frame(remote, reset, upsert, removed, &target, diff.refresh));
        }
        self.target = Some(target);
        changed
    }

    fn unavailable(&mut self, refresh: bool) {
        let remote = self.adapter.name();
        let target = failed(remote);
        if self.target.as_ref() != Some(&target) || refresh {
            emit(self.writer, frame(remote, false, Vec::new(), Vec::new(), &target, refresh));
            self.target = Some(target);
        }
    }
}

#[derive(Default)]
struct Backoff(usize);

impl Backoff {
    fn next(&mut self, changed: bool) -> Duration {
        const DELAYS: [u64; 5] = [2, 4, 8, 16, 30];
        if changed {
            self.0 = 0;
        }
        let delay = DELAYS[self.0];
        self.0 = (self.0 + 1).min(DELAYS.len() - 1);
        Duration::from_secs(delay)
    }
}

async fn discover(listing: &mut Listing<'_>, mut refresh: mpsc::Receiver<Refresh>, stop: CancellationToken) {
    let mut backoff = Backoff::default();
    let mut streaming = listing.adapter.offers_host();
    let mut requested: Option<Refresh> = None;
    while !stop.is_cancelled() {
        let changed = if streaming {
            match stream(listing, &mut refresh, &mut requested, &stop).await {
                End::Stopped => break,
                End::Unsupported => {
                    streaming = false;
                    backoff = Backoff::default();
                    continue;
                }
                End::Lost { listed } => {
                    listing.unavailable(requested.is_some());
                    listed
                }
            }
        } else {
            let due = requested.as_ref().map_or_else(|| Instant::now() + ANSWER_TIMEOUT, |r| r.deadline);
            let found = tokio::select! {
                biased;
                () = stop.cancelled() => break,
                next = refresh.recv(), if requested.is_none() => {
                    let Some(next) = next else { break };
                    requested = Some(next);
                    continue;
                }
                found = poll(listing.adapter, due) => found,
            };
            match found {
                Ok(upsert) => listing.update(Difference {
                    reset: true,
                    upsert,
                    removed: Vec::new(),
                    refresh: requested.is_some(),
                }),
                Err(_) => {
                    listing.unavailable(requested.is_some());
                    false
                }
            }
        };
        let force = requested.is_some();
        if let Some(request) = requested.take() {
            let _ = request.done.send(());
        }
        let delay = backoff.next(changed || force);
        requested = tokio::select! {
            () = stop.cancelled() => break,
            next = refresh.recv() => if let Some(next) = next { Some(next) } else { break },
            () = sleep(delay) => None,
        };
    }
}

struct Process(Child);

impl Process {
    fn spawn(cmd: Command, stdin: Stdio) -> Result<Self> {
        let child = tokio::process::Command::from(cmd)
            .env_remove("MU_SOURCES_WATCH")
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        Ok(Self(child))
    }

    async fn stop(mut self) {
        if let Some(pid) = self.0.id() {
            kill_group(pid);
            let _ = self.0.wait().await;
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(pid) = self.0.id() {
            kill_group(pid);
        }
    }
}

async fn poll(adapter: &Adapter, due: Instant) -> Result<Vec<AgentInfo>> {
    let mut process = Process::spawn(adapter.list_command()?, Stdio::null())?;
    let output = timeout_at(due, async {
        let mut out = String::new();
        process.0.stdout.take().context("missing list stdout")?.read_to_string(&mut out).await?;
        ensure!(process.0.wait().await?.success(), "list failed");
        parse_list(&out)
    })
    .await;
    process.stop().await;
    output?
}

enum End {
    Stopped,
    Unsupported,
    Lost { listed: bool },
}

async fn stream(
    listing: &mut Listing<'_>,
    refresh: &mut mpsc::Receiver<Refresh>,
    requested: &mut Option<Refresh>,
    stop: &CancellationToken,
) -> End {
    let Ok(Some(cmd)) = listing.adapter.watch_command() else { return End::Unsupported };
    let Ok(mut process) = Process::spawn(cmd, Stdio::piped()) else { return End::Lost { listed: false } };
    let (Some(mut to), Some(from)) = (process.0.stdin.take(), process.0.stdout.take()) else {
        process.stop().await;
        return End::Unsupported;
    };
    let mut lines = BufReader::new(from).lines();
    let initial_due = Instant::now() + ANSWER_TIMEOUT;
    let mut listed = false;
    let mut sent = false;
    let end = loop {
        let lost = End::Lost { listed };
        let due = requested.as_ref().map(|r| r.deadline).or((!listed).then_some(initial_due));
        if let Some(request) = requested.as_ref().filter(|_| !sent) {
            let result = tokio::select! {
                () = stop.cancelled() => break End::Stopped,
                result = timeout_at(request.deadline, to.write_all(b"refresh\n")) => result,
            };
            // Read EOF/status before classifying a failed startup: an old binary may have rejected the flag.
            if !matches!(result, Ok(Ok(()))) && listed {
                break lost;
            }
            sent = true;
        }
        tokio::select! {
            biased;
            () = stop.cancelled() => break End::Stopped,
            () = async { match due { Some(at) => sleep_until(at).await, None => pending().await } } => break lost,
            next = refresh.recv(), if requested.is_none() => {
                let Some(next) = next else { break End::Stopped };
                *requested = Some(next);
            }
            line = lines.next_line() => match line {
                Ok(Some(line)) => match Difference::parse(&line, !listed) {
                    Ok(diff) if !diff.refresh || (listed && requested.is_some()) => {
                        let acknowledged = diff.refresh;
                        listing.update(diff);
                        listed = true;
                        if acknowledged {
                            if let Some(request) = requested.take() {
                                let _ = request.done.send(());
                            }
                            sent = false;
                        }
                    }
                    _ => break if listed { lost } else { End::Unsupported },
                },
                Ok(None) if !listed => {
                    // A transport failure (SSH exit 255) does not establish that the watch is unsupported.
                    let status = tokio::select! {
                        () = stop.cancelled() => break End::Stopped,
                        result = timeout_at(due.unwrap_or(initial_due), process.0.wait()) => result,
                    };
                    break match status {
                        Ok(Ok(status)) if status.code().is_some_and(|code| code != 255) => End::Unsupported,
                        _ => lost,
                    };
                }
                _ => break lost,
            },
        }
    };
    drop(to);
    process.stop().await;
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_backoff_caps_and_restarts_on_change_or_request() {
        let mut backoff = Backoff::default();
        let delays: Vec<_> = (0..7).map(|_| backoff.next(false).as_secs()).collect();
        assert_eq!(delays, [2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(backoff.next(true).as_secs(), 2);
        assert_eq!(backoff.next(false).as_secs(), 4);
    }
}
