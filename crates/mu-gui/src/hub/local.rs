//! Workspace restore uses the first frame of the local watch so discovery can continue without relisting.
use crate::launch::{self, AgentRow};
use mu_common::paths::Home;
use serde::Deserialize;
use std::io;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio::time::{Instant as Timer, sleep_until, timeout_at};

#[derive(Debug, Deserialize)]
pub(super) struct Change {
    pub reset: bool,
    pub upsert: Vec<AgentRow>,
    pub removed: Vec<String>,
}

impl Change {
    pub fn apply(self, rows: &mut Vec<AgentRow>) -> bool {
        if self.reset {
            let changed = *rows != self.upsert;
            *rows = self.upsert;
            return changed;
        }
        let before = rows.len();
        rows.retain(|row| !self.removed.contains(&row.id));
        let mut changed = before != rows.len();
        for row in self.upsert {
            match rows.iter_mut().find(|old| old.id == row.id) {
                Some(old) if *old == row => continue,
                Some(old) => *old = row,
                None => rows.push(row),
            }
            changed = true;
        }
        if changed {
            rows.sort_by_key(|r| r.started);
        }
        changed
    }
}

type Update = (Instant, Result<Change, String>);

pub(crate) struct Local {
    pub(super) refresh: Sender<()>,
    pub(super) updates: Receiver<Update>,
}

impl Local {
    pub(super) fn start(home: &Home) -> Result<Self, String> {
        let (refresh, mut requests) = mpsc::channel(1);
        let (tx, updates) = mpsc::channel(8);
        let home = home.clone();
        let bin = launch::mu_binary();
        crate::io::connect(move || async move {
            let mut delay = 1;
            loop {
                let mut cmd = tokio::process::Command::from(launch::command(&home, &bin));
                cmd.args(["agent", "list", "--json", "--watch"]).stdin(Stdio::piped()).stdout(Stdio::piped());
                let reason = tokio::select! {
                    () = tx.closed() => return,
                    r = watch(cmd, &mut requests, &tx, &mut delay) => match r {
                        Ok(()) => return,
                        Err(e) => format!("Cannot watch local agents ({}): {e}", bin.display()),
                    }
                };
                if tx.send((Instant::now(), Err(reason))).await.is_err() {
                    return;
                }
                tokio::select! {
                    () = tx.closed() => return,
                    () = tokio::time::sleep(Duration::from_secs(delay)) => {},
                    _ = requests.recv() => {},
                }
                delay = (delay * 2).min(30);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Self { refresh, updates })
    }

    pub(crate) fn restore(home: &Home) -> (Result<Vec<AgentRow>, String>, Option<Self>) {
        crate::guard::blocking("listing agents to restore the workspace");
        let mut stream = match Self::start(home) {
            Ok(stream) => stream,
            Err(why) => return (Err(why), None),
        };
        let rows = match stream.updates.blocking_recv() {
            Some((_, update)) => update.map(|change| change.upsert),
            None => Err("The agent watch ended before listing the agents".into()),
        };
        (rows, Some(stream))
    }
}

async fn watch(
    mut cmd: tokio::process::Command,
    requests: &mut Receiver<()>,
    tx: &Sender<Update>,
    delay: &mut u64,
) -> io::Result<()> {
    let started = Instant::now();
    let mut child = cmd.kill_on_drop(true).spawn()?;
    let input = child.stdin.take().expect("piped stdin");
    let output = BufReader::new(child.stdout.take().expect("piped stdout"));
    follow(input, output, started, requests, tx, delay).await
}

#[derive(Deserialize)]
struct Frame {
    #[serde(flatten)]
    change: Change,
    #[serde(default)]
    refresh: bool,
}

fn timed_out() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "agent listing timed out")
}

pub(super) async fn follow(
    mut input: impl AsyncWrite + Unpin,
    output: impl AsyncBufRead + Unpin,
    mut asked: Instant,
    requests: &mut Receiver<()>,
    tx: &Sender<Update>,
    delay: &mut u64,
) -> io::Result<()> {
    let mut lines = output.lines();
    let mut first = true;
    let mut refresh = None;
    let mut deadline = Timer::from_std(asked) + mu_front::limits::LIST_WAIT;
    loop {
        let line = tokio::select! {
            biased;
            () = sleep_until(deadline), if first || refresh.is_some() => return Err(timed_out()),
            request = requests.recv(), if !first && refresh.is_none() => {
                if request.is_none() { return Ok(()); }
                let requested = Instant::now();
                refresh = Some(requested);
                deadline = Timer::from_std(requested) + mu_front::limits::LIST_WAIT;
                timeout_at(deadline, input.write_all(b"refresh\n")).await.map_err(|_| timed_out())??;
                continue;
            }
            line = lines.next_line() => line?.ok_or_else(|| io::Error::other("watch stream closed"))?,
        };
        let Frame { change, refresh: acknowledged } = serde_json::from_str(&line)?;
        if first && !change.reset {
            return Err(io::Error::other("missing initial agent listing"));
        }
        if acknowledged {
            asked = refresh.take().ok_or_else(|| io::Error::other("unexpected agent listing refresh reply"))?;
        }
        first = false;
        *delay = 1;
        if tx.send((asked, Ok(change))).await.is_err() {
            return Ok(());
        }
    }
}
