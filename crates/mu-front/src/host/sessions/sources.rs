//! Independent follow loops for the configured session sources.

use super::{Remote, SOURCE_WAIT, SourceListing, source_listing};
use mu_common::paths::Home;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant as Timer, sleep, timeout, timeout_at};

const WATCH_ENV: &str = "MU_SOURCES_WATCH";
const FIRST_DELAY: Duration = Duration::from_secs(2);
const MAX_DELAY: Duration = Duration::from_secs(30);
const CLOSE_WAIT: Duration = Duration::from_secs(1);
const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

type Publication = (Instant, Remote, HashSet<String>);
type Listing = (Instant, SourceListing);

/// Follows each source independently. A publication contains all current rows, but freshness applies only to
/// the named hosts. Closing either channel stops all the source processes.
pub async fn follow_sources(
    home: Home,
    sources: Vec<Vec<String>>,
    mut refresh: mpsc::Receiver<()>,
    out: mpsc::Sender<Publication>,
) {
    let sources: Vec<_> = sources.into_iter().filter(|argv| !argv.is_empty()).collect();
    // If this future is cancelled, closing these channels still lets workers shut their children down on EOF.
    let mut runs = Vec::new();
    let (wake, ready) = watch::channel(());
    let (tx, mut updates) = mpsc::channel(1);
    for (index, argv) in sources.iter().enumerate() {
        let worker = Worker { index, home: home.clone(), argv: argv.clone(), updates: tx.clone() };
        runs.push(tokio::spawn(worker.run(ready.clone())));
    }
    drop(tx);
    if sources.is_empty() {
        let _ = out.try_send((Instant::now(), Remote::default(), HashSet::new()));
        return;
    }
    collect(&sources, &mut updates, &mut refresh, &wake, &out).await;
    drop(wake);
    drop(updates);
    for run in runs {
        let _ = run.await;
    }
}

async fn collect(
    sources: &[Vec<String>],
    updates: &mut mpsc::Receiver<Update>,
    refresh: &mut mpsc::Receiver<()>,
    wake: &watch::Sender<()>,
    out: &mpsc::Sender<Publication>,
) {
    let mut state: Vec<SourceState> = sources.iter().map(|_| SourceState::Unavailable).collect();
    loop {
        let update = tokio::select! {
            biased;
            _ = out.closed() => return,
            requested = refresh.recv() => {
                if requested.is_none() {
                    return;
                }
                wake.send_replace(());
                continue;
            }
            update = updates.recv() => {
                let Some(update) = update else { return };
                update
            }
        };
        let (mut asked, fresh) = state[update.index].apply(update);
        let mut remote = Remote::default();
        for (argv, source) in sources.iter().zip(&state) {
            remote.add_source(
                argv,
                source.listings().map(|listings| {
                    listings.map(|(start, listing)| {
                        // Duplicate sources must not make an older observation of the same host look new.
                        if *start < asked && hosts(listing).any(|host| fresh.contains(host)) {
                            asked = *start;
                        }
                        listing
                    })
                }),
            );
        }
        loop {
            tokio::select! {
                biased;
                requested = refresh.recv() => {
                    if requested.is_none() {
                        return;
                    }
                    wake.send_replace(());
                }
                permit = out.reserve() => {
                    let Ok(permit) = permit else { return };
                    permit.send((asked, remote, fresh));
                    break;
                }
            }
        }
    }
}

fn hosts(listing: &SourceListing) -> impl Iterator<Item = &str> {
    listing
        .complete_hosts
        .iter()
        .map(String::as_str)
        .chain(listing.rows.iter().map(|(row, _, _)| row.host_label()))
        .filter(|host| !listing.failed_hosts.contains(*host) || listing.complete_hosts.contains(*host))
}

struct Update {
    index: usize,
    asked: Instant,
    change: Change,
}

enum Change {
    Poll(Option<SourceListing>),
    Frame(Frame),
}

enum SourceState {
    Unavailable,
    Poll(Listing),
    Watch(Vec<Watched>),
}

#[derive(Default)]
struct Watched {
    name: String,
    current: Option<Listing>,
    // Failed listings are not evidence; keep the last successful rows as a baseline for recovery deltas.
    hidden: SourceListing,
}

impl SourceState {
    fn listings(&self) -> Option<impl Iterator<Item = &Listing>> {
        let (poll, watch) = match self {
            Self::Unavailable => return None,
            Self::Poll(listing) => (Some(listing), &[][..]),
            Self::Watch(listings) => (None, listings.as_slice()),
        };
        Some(poll.into_iter().chain(watch.iter().filter_map(|remote| remote.current.as_ref())))
    }

    fn apply(&mut self, Update { asked, change, .. }: Update) -> (Instant, HashSet<String>) {
        let fresh = match change {
            Change::Poll(Some(listing)) => {
                let fresh = hosts(&listing).map(str::to_string).collect();
                *self = Self::Poll((asked, listing));
                fresh
            }
            Change::Poll(None) => {
                *self = Self::Unavailable;
                HashSet::new()
            }
            Change::Frame(frame) => {
                if !matches!(self, Self::Watch(_)) {
                    *self = Self::Watch(Vec::new());
                }
                let Self::Watch(listings) = self else { unreachable!() };
                if frame.reset && !frame.listing.failed_hosts.is_empty() {
                    // The configuration was withdrawn, not temporarily unreachable.
                    listings.retain(|remote| remote.name != frame.remote);
                    return (asked, HashSet::new());
                }
                let fresh = if frame.listing.failed_hosts.is_empty() {
                    HashSet::from([frame.remote.clone()])
                } else {
                    HashSet::new()
                };
                if !listings.iter().any(|remote| remote.name == frame.remote) {
                    listings.push(Watched { name: frame.remote.clone(), ..Default::default() });
                }
                if let Some(remote) = listings.iter_mut().find(|remote| remote.name == frame.remote) {
                    let previous = remote.current.take().map(|(_, listing)| listing).unwrap_or_default();
                    if frame.listing.failed_hosts.is_empty() {
                        let baseline = if previous.failed_hosts.is_empty() {
                            previous
                        } else {
                            std::mem::take(&mut remote.hidden)
                        };
                        remote.current = Some((asked, frame.merge(baseline)));
                    } else {
                        if previous.failed_hosts.is_empty() {
                            remote.hidden = previous;
                        }
                        remote.current = Some((asked, frame.listing));
                    }
                }
                fresh
            }
        };
        (asked, fresh)
    }
}

#[derive(Deserialize)]
struct Delta {
    watch: u32,
    remote: String,
    reset: bool,
    upsert: Vec<Value>,
    removed: Vec<String>,
    target: Value,
    #[serde(default)]
    refresh: bool,
}

struct Frame {
    remote: String,
    reset: bool,
    listing: SourceListing,
    removed: HashSet<String>,
    refresh: bool,
}

impl Frame {
    fn parse(value: Value) -> Option<Self> {
        let Delta { watch, remote, reset, upsert, removed, target, refresh } = serde_json::from_value(value).ok()?;
        if watch != 1
            || remote.trim().is_empty()
            || target.get("remote")?.as_str()? != remote
            || target.get("id").is_some()
        {
            return None;
        }
        let complete = target.get("list_complete").and_then(Value::as_bool) == Some(true);
        let failed = target.get("list_failed").and_then(Value::as_bool) == Some(true);
        if complete == failed || failed && (!upsert.is_empty() || target.as_object()?.len() != 2) {
            return None;
        }
        let mut listing = SourceListing::default();
        listing.record(&remote, target)?;
        let removed: HashSet<_> = removed.into_iter().collect();
        let mut ids = HashSet::new();
        for row in upsert {
            let id = row.get("id")?.as_str()?;
            if id.is_empty()
                || removed.contains(id)
                || !ids.insert(id.to_string())
                || row.get("host")?.as_str()? != remote
            {
                return None;
            }
            listing.record(&remote, row)?;
        }
        Some(Self { remote, reset, listing, removed, refresh })
    }

    fn merge(mut self, previous: SourceListing) -> SourceListing {
        if self.reset || !self.listing.failed_hosts.is_empty() {
            return self.listing;
        }
        let mut order: HashMap<_, _> =
            self.listing.rows.iter().enumerate().map(|(i, (row, _, _))| (row.agent_id(), i)).collect();
        let mut new: Vec<_> = self.listing.rows.drain(..).map(Some).collect();
        self.listing.rows = previous
            .rows
            .into_iter()
            .filter_map(|row| {
                let id = row.0.agent_id();
                if self.removed.contains(&id) {
                    None
                } else if let Some(i) = order.remove(&id) {
                    new[i].take()
                } else {
                    Some(row)
                }
            })
            .collect();
        self.listing.rows.extend(new.into_iter().flatten());
        self.listing
    }
}

pub(super) fn source_command(home: &Home, argv: &[String]) -> Command {
    let mut cmd = home.tokio_command(&argv[0]);
    cmd.args(&argv[1..])
        .env(mu_base::contracts::SOURCES_ENV, mu_base::contracts::SOURCES.to_string())
        .env_remove(WATCH_ENV);
    cmd
}

fn can_watch(argv: &[String]) -> bool {
    matches!(argv, [program, remote, rows] | [program, remote, rows, _]
        if Path::new(program).file_name().is_some_and(|name| name == "mu") && remote == "remote" && rows == "rows")
}

struct Process {
    child: Child,
    pgid: i32,
}

impl Process {
    fn spawn(home: &Home, argv: &[String], probe: bool) -> Option<Self> {
        let mut cmd = source_command(home, argv);
        if probe {
            cmd.env(WATCH_ENV, "1");
        }
        let child = cmd
            .stdin(if probe { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let pgid = child.id()? as i32;
        Some(Self { child, pgid })
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // Killing only the leader would leave ssh or a script's descendants holding the pipes.
        mu_base::process::kill_group(self.pgid, libc::SIGKILL);
    }
}

struct Worker {
    index: usize,
    home: Home,
    argv: Vec<String>,
    updates: mpsc::Sender<Update>,
}

enum Run {
    Poll(Option<SourceListing>, bool),
    StreamEnded,
    Refresh,
    Closed,
}

impl Worker {
    async fn publish(&self, asked: Instant, change: Change) -> bool {
        self.updates.send(Update { index: self.index, asked, change }).await.is_ok()
    }

    async fn run(self, mut refresh: watch::Receiver<()>) {
        let supports_probe = can_watch(&self.argv);
        let mut probe = supports_probe;
        let mut delay = FIRST_DELAY;
        let mut previous = None;
        loop {
            let asked = Instant::now();
            let (listing, legacy) = match self.attempt(asked, probe, &mut refresh).await {
                Run::Poll(listing, legacy) => (listing, legacy),
                Run::StreamEnded => (None, false),
                Run::Refresh => {
                    delay = FIRST_DELAY;
                    continue;
                }
                Run::Closed => return,
            };
            probe &= !legacy;
            if listing.is_some() && listing != previous {
                delay = FIRST_DELAY;
            }
            previous = listing.clone();
            if !self.publish(asked, Change::Poll(listing)).await {
                return;
            }
            tokio::select! {
                biased;
                requested = refresh.changed() => {
                    if requested.is_err() {
                        return;
                    }
                    delay = FIRST_DELAY;
                }
                _ = sleep(delay) => delay = (delay * 2).min(MAX_DELAY),
            }
        }
    }

    async fn attempt(&self, asked: Instant, probe: bool, refresh: &mut watch::Receiver<()>) -> Run {
        let Some(mut process) = Process::spawn(&self.home, &self.argv, probe) else { return Run::Poll(None, false) };
        let Some(stdout) = process.child.stdout.take() else { return Run::Poll(None, false) };
        let mut records = Records { reader: BufReader::new(stdout), line: Vec::new() };
        let result = self.read(asked, probe, &mut process.child, &mut records, refresh).await;
        if probe {
            // A final frame must not block or break the pipe before the watcher can clean up on stdin EOF.
            drop(process.child.stdin.take());
            let close = async {
                let mut sink = tokio::io::sink();
                tokio::select! {
                    status = process.child.wait() => status,
                    _ = tokio::io::copy(&mut records.reader, &mut sink) => process.child.wait().await,
                }
            };
            if timeout(CLOSE_WAIT, close).await.is_err() {
                mu_base::process::kill_group(process.pgid, libc::SIGTERM);
                let _ = timeout(CLOSE_WAIT, process.child.wait()).await;
            }
        }
        result
    }

    async fn read(
        &self,
        asked: Instant,
        probe: bool,
        child: &mut Child,
        records: &mut Records,
        refresh: &mut watch::Receiver<()>,
    ) -> Run {
        let deadline = Timer::now() + SOURCE_WAIT;
        let mut out = String::new();
        if probe {
            let first = tokio::select! {
                biased;
                requested = refresh.changed() => return if requested.is_ok() { Run::Refresh } else { Run::Closed },
                result = timeout_at(deadline, records.next()) => match result {
                    Ok(Ok(line)) => line,
                    _ => return Run::Poll(None, false),
                }
            };
            if let Some(value) = first.as_deref().and_then(|line| serde_json::from_str::<Value>(line).ok())
                && value.get("watch").and_then(Value::as_u64) == Some(1)
            {
                return self.stream(asked, value, child, records, refresh).await;
            }
            drop(child.stdin.take());
            out = first.unwrap_or_default();
        }
        let legacy = probe && !out.is_empty();
        let collect = async {
            let read = async {
                let remaining = MAX_SOURCE_BYTES - out.len();
                let got = (&mut records.reader).take(remaining as u64 + 1).read_to_string(&mut out).await?;
                if got > remaining {
                    return Err(output_too_large());
                }
                Ok(out)
            };
            let (status, out) = tokio::try_join!(child.wait(), read)?;
            Ok::<_, io::Error>(status.success().then(|| source_listing(&self.argv[0], &out)))
        };
        tokio::select! {
            biased;
            requested = refresh.changed() => if requested.is_ok() { Run::Refresh } else { Run::Closed },
            result = timeout_at(deadline, collect) => Run::Poll(result.ok().and_then(Result::ok).flatten(), legacy),
        }
    }

    async fn stream(
        &self,
        asked: Instant,
        value: Value,
        child: &mut Child,
        records: &mut Records,
        refresh: &mut watch::Receiver<()>,
    ) -> Run {
        let Some(mut stdin) = child.stdin.take() else { return Run::StreamEnded };
        let mut next = if value == serde_json::json!({"watch":1,"empty":true}) {
            if !self.publish(asked, Change::Poll(Some(SourceListing::default()))).await {
                return Run::Closed;
            }
            None
        } else {
            Some(value)
        };
        let mut known = HashMap::new();
        let mut pending = None;
        let mut acknowledged = HashSet::new();
        let mut queued = false;
        let timeout = sleep(SOURCE_WAIT);
        tokio::pin!(timeout);
        loop {
            if let Some(value) = next.take() {
                if value == serde_json::json!({"watch":1,"refresh":true}) {
                    if pending.take().is_none() {
                        return Run::StreamEnded;
                    }
                    acknowledged.clear();
                } else {
                    let Some(frame) = Frame::parse(value) else { return Run::StreamEnded };
                    let failed = !frame.listing.failed_hosts.is_empty();
                    let previous = known.get(&frame.remote).copied();
                    if !failed && !frame.reset && previous.is_none() {
                        return Run::StreamEnded;
                    }
                    let previous_asked = previous.unwrap_or(asked);
                    let started = if frame.refresh {
                        let Some(requested) = pending else { return Run::StreamEnded };
                        if !acknowledged.insert(frame.remote.clone()) {
                            return Run::StreamEnded;
                        }
                        if failed { previous_asked } else { requested }
                    } else {
                        previous_asked
                    };
                    if failed && frame.reset {
                        known.remove(&frame.remote);
                    } else {
                        known.insert(frame.remote.clone(), started);
                    }
                    if !self.publish(started, Change::Frame(frame)).await {
                        return Run::Closed;
                    }
                }
            }
            if queued && pending.is_none() {
                queued = false;
                pending = Some(Instant::now());
                let deadline = Timer::now() + SOURCE_WAIT;
                if !matches!(timeout_at(deadline, stdin.write_all(b"refresh\n")).await, Ok(Ok(()))) {
                    return Run::StreamEnded;
                }
                timeout.as_mut().reset(deadline);
            }
            tokio::select! {
                biased;
                _ = child.wait() => return Run::StreamEnded,
                _ = &mut timeout, if pending.is_some() => return Run::StreamEnded,
                requested = refresh.changed() => {
                    if requested.is_err() {
                        return Run::Closed;
                    }
                    queued = true;
                }
                result = records.next() => match result {
                    Ok(Some(line)) if line.trim().is_empty() => {},
                    Ok(Some(line)) => match serde_json::from_str(&line) {
                        Ok(value) => next = Some(value),
                        Err(_) => return Run::StreamEnded,
                    },
                    _ => return Run::StreamEnded,
                },
            }
        }
    }
}

struct Records {
    reader: BufReader<ChildStdout>,
    line: Vec<u8>,
}

impl Records {
    // Keep an incomplete record across cancellation by a refresh, without accepting an unbounded line.
    async fn next(&mut self) -> io::Result<Option<String>> {
        loop {
            let bytes = self.reader.fill_buf().await?;
            if bytes.is_empty() {
                break;
            }
            let newline = bytes.iter().position(|byte| *byte == b'\n');
            let used = newline.map_or(bytes.len(), |i| i + 1);
            if used > MAX_SOURCE_BYTES - self.line.len() {
                return Err(output_too_large());
            }
            self.line.extend_from_slice(&bytes[..used]);
            self.reader.consume(used);
            if newline.is_some() {
                break;
            }
        }
        if self.line.is_empty() {
            Ok(None)
        } else {
            String::from_utf8(std::mem::take(&mut self.line))
                .map(Some)
                .map_err(|why| io::Error::new(io::ErrorKind::InvalidData, why))
        }
    }
}

fn output_too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "session source output exceeds its byte limit")
}

#[cfg(test)]
mod tests;
