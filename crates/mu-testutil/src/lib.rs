//! Helpers shared by mu's test suites. Dev-only: nothing here ships in the binary.

#![allow(clippy::unwrap_used)] // test-only helpers: panicking on failure is the point
use std::future::Future;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// A private `MU_HOME` for this test process, created once, with no omp profile, so per-profile state
/// is `MU_HOME` itself whatever the developer's shell sets. Tests that touch mu's state (sessions,
/// blobs) call it first so they never write to the real `~/.mu`. A home this call created is removed
/// at process exit; one given by `MU_TEST_HOME` belongs to the test that spawned this process.
pub fn home() -> &'static Path {
    static H: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    static OWNED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    extern "C" fn remove_owned() {
        if let Some(d) = OWNED.get() {
            reap_dir(d);
            let _ = std::fs::remove_dir_all(d);
        }
    }
    H.get_or_init(|| {
        // A spawned test binary (tests/modes.rs) is given its home by the test that starts it.
        let d = match std::env::var_os("MU_TEST_HOME") {
            Some(d) => PathBuf::from(d),
            None => {
                let d = std::env::temp_dir().join(format!("mu-test-home-{}", uuid::Uuid::new_v4()));
                let _ = OWNED.set(d.clone());
                // SAFETY: the handler only reads a `OnceLock` and removes a directory.
                unsafe { libc::atexit(remove_owned) };
                d
            }
        };
        std::fs::create_dir_all(&d).unwrap();
        // SAFETY: set once, before any test in this process reads it through `home()`.
        unsafe {
            std::env::set_var("MU_HOME", &d);
            for k in ["MU_PROFILE", "OMP_PROFILE", "PI_PROFILE"] {
                std::env::remove_var(k);
            }
        }
        d
    })
}

/// One canned HTTP response of a `fake_server`.
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Reply {
    pub fn new(status: u16, body: &str) -> Self {
        Self { status, headers: Vec::new(), body: body.into() }
    }

    pub fn header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
}

/// A local HTTP server answering each request with the next reply (the last one repeats).
/// Returns its base URL (`http://127.0.0.1:<port>`) and the raw text of every request received,
/// headers and body, in order.
pub async fn fake_server(replies: Vec<Reply>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let mut i = 0;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { return };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            let (head_end, want) = loop {
                let n = sock.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break (buf.len(), buf.len());
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                        .unwrap_or(0);
                    break (p + 4, p + 4 + len);
                }
            };
            while buf.len() < want {
                let n = sock.read(&mut chunk).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            let _ = head_end;
            log.lock().unwrap().push(String::from_utf8_lossy(&buf).into_owned());
            let r = &replies[i.min(replies.len() - 1)];
            i += 1;
            let mut out =
                format!("HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n", r.status, r.body.len());
            for (k, v) in &r.headers {
                out.push_str(&format!("{k}: {v}\r\n"));
            }
            out.push_str("\r\n");
            out.push_str(&r.body);
            let _ = sock.write_all(out.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    (base, seen)
}

/// A fresh, empty, canonical temp dir. It is under `/tmp` with a short name: an agent's socket lives below it
/// (`run/<id>.sock`) and macOS's `$TMPDIR` alone leaves too little of the 100-byte socket path limit.
/// When the guard drops, any `mu` or `mu-remote` processes recorded under it are killed and the directory is
/// removed, so keep the guard for as long as the path is used.
pub fn tmp() -> TempDir {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(|| sweep_stale_in(Path::new("/tmp"), STALE_TMP_AGE));
    let d = PathBuf::from("/tmp").join(format!("mu-t-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
    std::fs::create_dir_all(&d).unwrap();
    TempDir(d.canonicalize().unwrap())
}

/// Guard for a directory made by `tmp()`: reaps any recorded `mu`/`mu-remote` processes and removes it on drop.
#[derive(Debug)]
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        reap_dir(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const STALE_TMP_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Kills any live `mu` or `mu-remote` processes whose pid is recorded under `dir` (`run/*.json` or
/// `workers/*/state.json`) and waits briefly for them to exit. Never panics: safe to call from `Drop`.
pub fn reap_dir(dir: &Path) {
    let mut pids = Vec::new();
    collect_recorded_pids(dir, 0, &mut pids);
    if pids.is_empty() {
        return;
    }
    let self_pid = std::process::id() as i32;
    let self_pgid = unsafe { libc::getpgrp() };
    let mut killed = Vec::new();
    for pid in pids {
        if pid <= 1 || pid == self_pid || killed.contains(&pid) {
            continue;
        }
        // Fast path: skip dead processes without spawning `ps`.
        if unsafe { libc::kill(pid, 0) } != 0 {
            continue;
        }
        if !is_mu_process(pid) {
            continue;
        }
        let pgid = unsafe { libc::getpgid(pid) };
        if pgid == pid && pgid != self_pgid {
            // Detached agents and workers call `setsid()`, so their pid is their process group leader.
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        } else {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        killed.push(pid);
    }
    if killed.is_empty() {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        killed.retain(|&pid| pid_running(pid));
        if killed.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn collect_recorded_pids(dir: &Path, depth: usize, out: &mut Vec<i32>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let path = entry.path();
        if name == "run" {
            collect_json_pids(&path, out);
        } else if name == "workers" {
            if let Ok(workers) = std::fs::read_dir(&path) {
                for w in workers.flatten() {
                    if let Some(pid) = read_pid_json(&w.path().join("state.json")) {
                        out.push(pid);
                    }
                }
            }
        } else if name != ".git" && name != "sessions" && name != "blobs" && name != "empty-bin" {
            collect_recorded_pids(&path, depth + 1, out);
        }
    }
}

fn collect_json_pids(run_dir: &Path, out: &mut Vec<i32>) {
    let Ok(entries) = std::fs::read_dir(run_dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json")
            && let Some(pid) = read_pid_json(&path)
        {
            out.push(pid);
        }
    }
}

fn read_pid_json(path: &Path) -> Option<i32> {
    let text = std::fs::read_to_string(path).ok()?;
    let after = text.split_once("\"pid\"")?.1.trim_start().strip_prefix(':')?.trim_start();
    let end = after.find(|c: char| !c.is_ascii_digit() && c != '-').unwrap_or(after.len());
    after[..end].parse::<i32>().ok()
}

/// Whether `pid` is a live (non-zombie) `mu` or `mu-remote` process. Portable across Linux and macOS.
fn is_mu_process(pid: i32) -> bool {
    let Ok(out) = std::process::Command::new("ps").args(["-o", "stat=,comm=", "-p", &pid.to_string()]).output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let trimmed = text.trim();
    let Some((stat, comm)) = trimmed.split_once(char::is_whitespace) else {
        return false;
    };
    if stat.starts_with('Z') {
        return false;
    }
    Path::new(comm.trim()).file_name().and_then(|n| n.to_str()).is_some_and(|n| n == "mu" || n == "mu-remote")
}

/// Removes stale `mu-t-*` and `mrit-*` directories owned by the current user under `root`, reaping any
/// recorded `mu`/`mu-remote` processes first. Best-effort and never panics.
fn sweep_stale_in(root: &Path, max_age: std::time::Duration) {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::geteuid() };
    let now = std::time::SystemTime::now();
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with("mu-t-") && !name.starts_with("mrit-") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if !meta.is_dir() || meta.uid() != uid {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        let Ok(age) = now.duration_since(modified) else { continue };
        if age >= max_age {
            reap_dir(&path);
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for TempDir {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

/// Runs `git` in `dir` with a fixed identity, panics on failure, returns stdout.
pub fn sh(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A fresh git repo whose initial commit holds `a.txt` and `b.txt`, both `one\n`.
pub fn repo() -> TempDir {
    let d = tmp();
    sh(&d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "one\n").unwrap();
    std::fs::write(d.join("b.txt"), "one\n").unwrap();
    sh(&d, &["add", "."]);
    sh(&d, &["commit", "-qm", "init"]);
    d
}

/// A current-thread runtime with all drivers enabled.
pub fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// Runs `f` to completion on a fresh current-thread runtime.
pub fn block_on<F: Future>(f: F) -> F::Output {
    rt().block_on(f)
}

/// Like `block_on`, but inside a `LocalSet` so `spawn_local` works.
pub fn block_on_local<F: Future>(f: F) -> F::Output {
    rt().block_on(tokio::task::LocalSet::new().run_until(f))
}

/// Polls `ready` every 10 ms until it is true; panics naming `what` after 10 s. For waiting on
/// observable state (a file, a pid) instead of sleeping a fixed time.
pub async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if ready() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Waits for `file` to hold a pid (a script's `echo $$ > file`) and returns it.
pub async fn pid_in(file: &Path) -> i32 {
    wait_until(&format!("a pid in {}", file.display()), || {
        std::fs::read_to_string(file).is_ok_and(|s| s.trim().parse::<i32>().is_ok())
    })
    .await;
    std::fs::read_to_string(file).unwrap().trim().parse().unwrap()
}

/// Whether process `pid` is running: gone, or a zombie nothing reaps (a container whose PID 1 does
/// not reap, as in the release build), is not.
pub fn pid_running(pid: i32) -> bool {
    let Ok(out) = std::process::Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output() else {
        return false;
    };
    out.status.success() && !String::from_utf8_lossy(&out.stdout).trim_start().starts_with('Z')
}

/// Waits until process `pid` is gone.
pub async fn wait_gone(pid: i32) {
    wait_until(&format!("pid {pid} to end"), || !pid_running(pid)).await;
}

/// Writes an executable file at `path` (mode `0755`) from a child process so the test process
/// never holds a writable file descriptor to its inode. A concurrent `fork()` from another test
/// thread therefore cannot inherit a writer and trigger `ETXTBSY` when `path` is executed.
pub fn write_executable(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let path = path.as_ref();
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod -- 755 "$1""#, "write_executable"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("write_executable({}): spawn /bin/sh: {e}", path.display()));
    let write_res = {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(content.as_ref())
    };
    let out = child.wait_with_output().unwrap_or_else(|e| panic!("write_executable({}): wait: {e}", path.display()));
    assert!(
        out.status.success(),
        "write_executable({}) failed ({}): {}",
        path.display(),
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    write_res.unwrap_or_else(|e| panic!("write_executable({}): write stdin: {e}", path.display()));
}

/// A key press with no modifiers.
pub fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub fn key_mods(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reap_dir_ignores_special_self_and_non_mu_pids() {
        let dir = tmp();
        let run = dir.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let mut sleeper = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let sleeper_pid = sleeper.id() as i32;
        std::fs::write(run.join("init.json"), r#"{"pid":1}"#).unwrap();
        std::fs::write(run.join("zero.json"), r#"{"pid":0}"#).unwrap();
        std::fs::write(run.join("neg.json"), r#"{"pid":-1}"#).unwrap();
        std::fs::write(run.join("self.json"), format!(r#"{{"pid":{}}}"#, std::process::id())).unwrap();
        std::fs::write(run.join("other.json"), format!(r#"{{"pid":{sleeper_pid}}}"#)).unwrap();
        std::fs::write(run.join("bad.json"), "not json").unwrap();

        reap_dir(&dir);

        // Neither self nor an unrelated non-mu process was killed.
        assert!(pid_running(sleeper_pid));
        let _ = sleeper.kill();
        let _ = sleeper.wait();
    }

    #[test]
    fn sweep_stale_removes_only_matching_dirs_older_than_max_age() {
        let root = tmp();
        let old_mu = root.join("mu-t-old0000001");
        let old_mrit = root.join("mrit-old00001");
        let keep_other = root.join("unrelated-dir");
        std::fs::create_dir_all(&old_mu).unwrap();
        std::fs::create_dir_all(&old_mrit).unwrap();
        std::fs::create_dir_all(&keep_other).unwrap();

        // max_age = ZERO treats every existing matching dir as stale.
        sweep_stale_in(&root, std::time::Duration::ZERO);
        assert!(!old_mu.exists());
        assert!(!old_mrit.exists());
        assert!(keep_other.exists());

        // A large max_age leaves fresh matching dirs alone.
        let fresh_mu = root.join("mu-t-fresh00001");
        std::fs::create_dir_all(&fresh_mu).unwrap();
        sweep_stale_in(&root, std::time::Duration::from_secs(3600));
        assert!(fresh_mu.exists());
    }

    #[test]
    fn write_executable_never_hits_etxtbsy_under_concurrent_forks() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tmp();
        let stop = Arc::new(AtomicBool::new(false));
        let forker = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = std::process::Command::new("/bin/sh").args(["-c", ":"]).status();
                }
            })
        };
        for i in 0..40 {
            let script = dir.path().join(format!("s-{i}.sh"));
            write_executable(&script, format!("#!/bin/sh\necho ok-{i}\n"));
            let out = std::process::Command::new(&script).output().unwrap();
            assert!(out.status.success(), "script {i} failed: {}", out.status);
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("ok-{i}"));
        }
        stop.store(true, Ordering::Relaxed);
        forker.join().unwrap();
    }
}
