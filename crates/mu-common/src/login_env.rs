//! The environment a login shell would give a program: what an app started from the Dock or a launcher lacks, since
//! it gets the system's `PATH` and none of the variables the user's shell startup files set.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const MARKER: &str = "__mu_login_env__";
const TIMEOUT: Duration = Duration::from_secs(5);
/// Set by the shell itself for the one-off process that prints the environment, not by the user.
const SHELL_OWN: [&str; 5] = ["PWD", "OLDPWD", "SHLVL", "_", "SHELL"];

/// The variables to set from the user's login shell: `PATH` always, since the launcher's is the system default, and
/// any other variable the process does not already have. `None` when the shell fails or takes over five seconds.
/// Blocks; the caller applies the result before any thread starts.
pub fn load() -> Option<Vec<(String, String)>> {
    let shell = std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh".into() } else { "/bin/sh".into() });
    let env = run(&shell, TIMEOUT)?;
    Some(select(env, |k| std::env::var_os(k)))
}

/// `-i` as well as `-l`: zsh reads `.zshrc` only interactively, and that is where most people set `PATH`.
fn run(shell: &OsString, timeout: Duration) -> Option<Vec<(String, String)>> {
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", &format!("printf '%s' {MARKER}; env -0")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let _ = tx.send(out);
    });
    let Ok(out) = rx.recv_timeout(timeout) else {
        // The shell and whatever its startup files started share its group.
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: killpg only signals the group the child leads.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
        let _ = child.wait();
        return None;
    };
    child.wait().ok().filter(|s| s.success())?;
    parse(&out)
}

/// The `NAME=value` entries after the marker, NUL-separated. What the startup files printed before it is skipped.
fn parse(out: &[u8]) -> Option<Vec<(String, String)>> {
    let at = out.windows(MARKER.len()).position(|w| w == MARKER.as_bytes())?;
    let vars = out[at + MARKER.len()..]
        .split(|b| *b == 0)
        .filter_map(|e| {
            let e = String::from_utf8(e.to_vec()).ok()?;
            let (k, v) = e.split_once('=')?;
            (!k.is_empty()).then(|| (k.to_string(), v.to_string()))
        })
        .collect::<Vec<_>>();
    (!vars.is_empty()).then_some(vars)
}

fn select(env: Vec<(String, String)>, current: impl Fn(&str) -> Option<OsString>) -> Vec<(String, String)> {
    env.into_iter().filter(|(k, _)| !SHELL_OWN.contains(&k.as_str()) && (k == "PATH" || current(k).is_none())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// Writing a script and spawning it while another thread forks fails with "Text file busy": the fork holds the
    /// script's write descriptor until it execs. One lock around each write-and-spawn keeps the two apart.
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn run_script(name: &str, body: &str, timeout: Duration) -> Option<Vec<(String, String)>> {
        let _lock = SPAWN.lock().unwrap_or_else(|e| e.into_inner());
        run(&script(name, body), timeout)
    }

    fn script(name: &str, body: &str) -> OsString {
        let dir: PathBuf = std::env::temp_dir().join(format!("mu-login-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path.into_os_string()
    }

    fn entry(k: &str, v: &str) -> (String, String) {
        (k.to_string(), v.to_string())
    }

    #[test]
    fn parse_skips_what_startup_files_print_and_keeps_awkward_values() {
        let out = format!("motd\n{MARKER}A=1\0B=x=y\nz\0\0NOEQUALS\0");
        assert_eq!(parse(out.as_bytes()), Some(vec![entry("A", "1"), entry("B", "x=y\nz")]));
        assert_eq!(parse(b"no marker A=1\0"), None);
        assert_eq!(parse(MARKER.as_bytes()), None);
    }

    #[test]
    fn select_replaces_path_and_fills_only_unset_variables() {
        let env = vec![
            entry("PATH", "/shell/bin"),
            entry("MU_PROFILE", "work"),
            entry("HOME", "/shell/home"),
            entry("PWD", "/x"),
            entry("SHLVL", "2"),
        ];
        let set = |k: &str| (k == "PATH" || k == "HOME").then(|| OsString::from("launcher"));
        assert_eq!(select(env, set), vec![entry("PATH", "/shell/bin"), entry("MU_PROFILE", "work")]);
    }

    #[test]
    fn run_reads_the_shells_environment() {
        let body = format!("printf 'rc noise\\n{MARKER}PATH=/a:/b\\0MU_PROFILE=work\\0'");
        assert_eq!(
            run_script("env-shell", &body, TIMEOUT),
            Some(vec![entry("PATH", "/a:/b"), entry("MU_PROFILE", "work")])
        );
    }

    #[test]
    fn run_gives_up_on_a_failing_or_hanging_shell() {
        assert_eq!(run_script("failing-shell", &format!("printf '{MARKER}A=1\\0'; exit 1"), TIMEOUT), None);
        let started = std::time::Instant::now();
        assert_eq!(run_script("hanging-shell", "exec sleep 60", Duration::from_millis(200)), None);
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
