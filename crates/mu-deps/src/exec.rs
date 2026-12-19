//! Running a planned operation.

use crate::{Engine, Operation};
use mu_base::config::{Edit, Setting, edit_config};
use mu_base::dependencies::Step;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

/// Stops a running operation. Clones share the state.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Inner>);

#[derive(Default)]
struct Inner {
    flag: AtomicBool,
    /// The process group of the child that runs now.
    group: Mutex<Option<i32>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.0.flag.store(true, Ordering::SeqCst);
        if let Some(g) = *self.0.group.lock().unwrap_or_else(|e| e.into_inner()) {
            signal(g);
        }
    }

    pub fn cancelled(&self) -> bool {
        self.0.flag.load(Ordering::SeqCst)
    }

    fn attach(&self, pid: u32) {
        let g = i32::try_from(pid).unwrap_or(0);
        *self.0.group.lock().unwrap_or_else(|e| e.into_inner()) = Some(g);
        // A cancel that came before the child existed.
        if self.cancelled() {
            signal(g);
        }
    }

    fn detach(&self) {
        *self.0.group.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// SIGTERM to the child's whole group, so the `curl` under a fetch script ends and the script's own cleanup runs.
fn signal(group: i32) {
    if group > 1 {
        // SAFETY: a signal to a process group this module created with `process_group(0)`.
        unsafe { libc::kill(-group, libc::SIGTERM) };
    }
}

/// Runs `program args` to the end with its output; the exit code (or -1) and the output.
pub fn capture(program: &Path, args: &[&str]) -> std::io::Result<(i32, String)> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::piped()).output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.code().unwrap_or(-1), text))
}

/// Runs `cmd` with its output, line by line, reported. `stdin` is written to it and closed.
fn stream(
    mut cmd: Command,
    stdin: Option<&str>,
    what: &str,
    cancel: &Cancel,
    emit: &mut dyn FnMut(Step),
) -> Result<(), String> {
    cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = cmd.spawn().map_err(|e| format!("cannot run {what}: {e}"))?;
    cancel.attach(child.id());
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let _ = pipe.write_all(text.as_bytes());
    }
    let (tx, rx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    if let Some(o) = child.stdout.take() {
        readers.push(pump(o, tx.clone()));
    }
    if let Some(e) = child.stderr.take() {
        readers.push(pump(e, tx.clone()));
    }
    drop(tx);
    let mut last = String::new();
    for line in rx {
        if !line.trim().is_empty() {
            last.clone_from(&line);
        }
        emit(Step::Output(line));
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait();
    cancel.detach();
    if cancel.cancelled() {
        return Err("cancelled".into());
    }
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!(
            "{what} failed ({}){}",
            s.code().map_or_else(|| "killed".to_string(), |c| format!("exit {c}")),
            if last.is_empty() { String::new() } else { format!(": {last}") }
        )),
        Err(e) => Err(format!("{what}: {e}")),
    }
}

fn pump(r: impl std::io::Read + Send + 'static, tx: mpsc::Sender<String>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(r).split(b'\n').map_while(Result::ok) {
            if tx.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                break;
            }
        }
    })
}

fn set_config(engine: &Engine, table: &str, key: &str, value: &str) -> Result<(), String> {
    edit_config(&engine.config_path, &[Edit { table: &[table], key, value: Some(Setting::Str(value)) }])
}

fn unset_config(engine: &Engine, table: &str, key: &str) -> Result<(), String> {
    edit_config(&engine.config_path, &[Edit { table: &[table], key, value: None }])
}

pub(crate) fn run(
    engine: &Engine,
    op: &Operation,
    cancel: &Cancel,
    emit: &mut dyn FnMut(Step),
) -> Result<String, String> {
    if cancel.cancelled() {
        return Err("cancelled".into());
    }
    match op {
        Operation::Fetch { id, version, dest, keep_gateway } => {
            let script = if id == "omp" { &engine.scripts.omp } else { &engine.scripts.pi };
            // The gateway in use is written down before a second backend appears, and taken back if the fetch fails.
            let kept = match keep_gateway {
                Some(p) => {
                    set_config(engine, "gateway", "plugin", p)?;
                    true
                }
                None => false,
            };
            let mut cmd = Command::new("bash");
            cmd.args(["-s", "--", version]).arg(dest);
            let r = stream(cmd, Some(script), &format!("the {id} fetch"), cancel, emit);
            if r.is_err() && kept {
                let _ = unset_config(engine, "gateway", "plugin");
            }
            r?;
            Ok(format!("{id} {version} installed at {}", dest.display()))
        }
        Operation::Setup { program, args } => {
            let mut cmd = Command::new(program);
            cmd.args(args);
            stream(cmd, None, "the prediction weights setup", cancel, emit)?;
            Ok("the prediction weights are ready".into())
        }
        Operation::Remove { paths } => {
            let mut removed = Vec::new();
            for p in paths {
                let Ok(meta) = std::fs::symlink_metadata(p) else { continue };
                let r = if meta.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                r.map_err(|e| format!("{}: {e}", p.display()))?;
                removed.push(p.display().to_string());
            }
            Ok(if removed.is_empty() { "nothing to remove".into() } else { format!("removed {}", removed.join(", ")) })
        }
        Operation::SetConfig { table, key, value } => {
            set_config(engine, table, key, value)?;
            Ok(format!("`[{table}] {key} = \"{value}\"` written to {}", engine.config_path.display()))
        }
    }
}
