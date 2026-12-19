//! Asking a program for its version, and reading `upstream.toml`.

use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The version `upstream.toml` pins for `tool`.
pub fn pinned_in(toml: &str, tool: &str) -> Option<String> {
    let prefix = format!("{tool} = \"");
    toml.lines().find_map(|l| l.trim().strip_prefix(&prefix)?.split('"').next().map(str::to_string))
}

/// `omp --version` prints `omp/<ver>`; `pi --version` prints `<ver>`.
pub fn parse_tool_version(out: &str) -> Option<String> {
    let v = out.lines().next()?.trim();
    let v = v.strip_prefix("omp/").unwrap_or(v);
    (!v.is_empty()).then(|| v.to_string())
}

/// What `<bin> --version` prints, or `None` when it fails or takes longer than a few seconds (it is killed).
pub fn probe_output(bin: &Path) -> Option<String> {
    let mut child = Command::new(bin)
        .arg("--version")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    // A wrapper may leave stdout open in a descendant. Never block waiting for its EOF.
    let fd = out.as_raw_fd();
    // SAFETY: this is our live read end of the pipe, initially blocking and read-only.
    let nonblocking = unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } != -1;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut bytes = Vec::new();
    while nonblocking && Instant::now() < deadline {
        let exited = child.try_wait();
        let mut buf = [0; 4096];
        match out.read(&mut buf) {
            Ok(n) if n > 0 => {
                if bytes.len() + n > buf.len() {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
                continue;
            }
            Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => break,
            _ => {}
        }
        match exited {
            Ok(Some(status)) => return status.success().then(|| String::from_utf8(bytes).ok()).flatten(),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break,
        }
    }
    if matches!(child.try_wait(), Ok(None)) {
        // SAFETY: the unreaped child leads the private process group created above.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    }
    let _ = child.wait();
    None
}

/// `omp --version` or `pi --version`, as the version.
pub fn probe_version(bin: &Path) -> Option<String> {
    parse_tool_version(&probe_output(bin)?)
}

/// The first dotted version number in a `--version` line (`2.1.332 (Claude Code)`, `codex-cli 0.40.1`).
pub(crate) fn semver_in(out: &str) -> Option<String> {
    let line = out.lines().next()?;
    line.split_whitespace()
        .map(|t| t.trim_start_matches('v'))
        .find(|t| t.split('.').count() >= 2 && t.split('.').next().is_some_and(|m| m.parse::<u32>().is_ok()))
        .map(str::to_string)
}

pub(crate) fn triple(v: &str) -> Option<(u32, u32, u32)> {
    let mut p = v.split('.');
    let major = p.next()?.parse().ok()?;
    let minor = p.next()?.parse().ok()?;
    let patch: String = p.next()?.chars().take_while(char::is_ascii_digit).collect();
    Some((major, minor, patch.parse().ok()?))
}
