//! `mu agent --detach`: start the agent in the background and return once it listens.
//!
//! The agent is a second `mu agent --detached` process in a session of its own (`setsid`), so closing
//! the terminal or the ssh connection that ran this command does not reach it. Its output goes to
//! `<profile home>/logs/agent-<id>.log`. This process prints `{"id":ID}` when the agent's socket is up.
//!
//! With `--mobile` it prints `{"id":ID,"cwd":DIR}`, and resuming the file of a session that an agent or terminal
//! already serves prints that holder's instead of starting anything.

use anyhow::{Context, Result, bail};
use mu_common::paths;
use mu_session::session::{list, listen, owner};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const START_WAIT: Duration = Duration::from_secs(60);

/// The id and directory of the agent or terminal that already serves the session file `path`.
fn holder(path: &Path) -> Option<(String, Option<std::path::PathBuf>)> {
    let live = owner::live_session(path)?;
    let serves = matches!(live.kind.as_deref(), Some("agent" | "tui"))
        && listen::socket_path(&live.path).ok()?.metadata().ok()?.file_type().is_socket();
    serves.then(|| (list::id_of(&live.path), live.cwd))
}

fn print_mobile(id: &str, cwd: Option<std::path::PathBuf>) -> Result<()> {
    let cwd = match cwd {
        Some(cwd) => cwd,
        None => std::env::current_dir()?,
    };
    println!("{}", serde_json::json!({ "id": id, "cwd": cwd.to_string_lossy() }));
    Ok(())
}

pub fn run(mobile: bool, resume: Option<&Path>) -> Result<i32> {
    let held = resume.filter(|p| mobile && p.is_absolute()).and_then(holder);
    if let Some((id, cwd)) = held {
        print_mobile(&id, cwd)?;
        return Ok(0);
    }
    let kind = "agent";
    let logs = paths::profile_home().join("logs");
    mu_common::fs::create_private_dir(&logs).with_context(|| logs.display().to_string())?;
    let starting = logs.join(format!("{kind}-starting-{}.log", std::process::id()));
    let log = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&starting)
        .with_context(|| starting.display().to_string())?;
    let exe = paths::self_exe().context("cannot locate mu")?;
    let mut command = Command::new(exe);
    command
        .args(std::env::args_os().skip(1).filter(|a| a != "--detach" && a != "--mobile"))
        .arg("--detached")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(log);
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            mu_base::process::clear_signal_mask()
        })
    };
    let mut child = command.spawn().context("cannot start the agent")?;
    let stdout = child.stdout.take().context("the agent has no stdout")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx.recv_timeout(START_WAIT).unwrap_or_default();
    let id = serde_json::from_str::<serde_json::Value>(&line)
        .ok()
        .and_then(|v| v["session"].as_str().or(v["id"].as_str()).map(String::from));
    let Some(id) = id else {
        let _ = child.kill();
        let _ = child.wait();
        let tail: Vec<String> = std::fs::read_to_string(&starting)
            .unwrap_or_default()
            .lines()
            .rev()
            .take(5)
            .map(String::from)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        bail!(
            "the agent did not start ({}){}",
            starting.display(),
            if tail.is_empty() { String::new() } else { format!(": {}", tail.join(" | ")) }
        );
    };
    // The open descriptor follows the rename.
    let _ = std::fs::rename(&starting, logs.join(format!("{kind}-{id}.log")));
    if mobile {
        print_mobile(&id, owner::record_cwd(&id))?;
    } else {
        println!("{}", serde_json::json!({ "id": id }));
    }
    Ok(0)
}
