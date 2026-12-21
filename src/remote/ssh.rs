//! The command lines `mu remote` runs: `ssh -T -o BatchMode=yes HOST mu ...`. Every call shares one multiplexed
//! connection (ControlMaster), which also carries the port forwards.

use super::host::StartAgent;
use anyhow::{Context, Result, bail};
use mu_common::text::sh_quote as quote;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The ssh program; `MU_SSH_PROGRAM` replaces it (tests use a fake).
pub fn program() -> String {
    std::env::var("MU_SSH_PROGRAM").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "ssh".to_string())
}

/// The directory of the ssh control sockets: `$XDG_RUNTIME_DIR/mu-remote` when that is set and absolute, else
/// `/tmp/mu-remote-<uid>` (not `$TMPDIR`: macOS's is long and a unix socket path holds about 100 bytes). It must
/// belong to this user and be closed to everyone else.
pub fn control_dir() -> Result<PathBuf> {
    control_dir_in(std::env::var("XDG_RUNTIME_DIR").ok().as_deref())
}

fn control_dir_in(runtime: Option<&str>) -> Result<PathBuf> {
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = match runtime.map(Path::new).filter(|p| p.is_absolute()) {
        Some(r) => r.join("mu-remote"),
        None => PathBuf::from(format!("/tmp/mu-remote-{uid}")),
    };
    if std::fs::symlink_metadata(&dir).is_err() {
        mu_common::fs::create_private_dir(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let m = std::fs::symlink_metadata(&dir).with_context(|| dir.display().to_string())?;
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o777 != 0o700 {
        bail!("{} is not private to you", dir.display());
    }
    Ok(dir)
}

/// Server keepalives let the attach client detect a silent transport failure and reconnect.
const ALIVE_EVERY: &str = "ServerAliveInterval=15";
const ALIVE_MISSES: &str = "ServerAliveCountMax=3";

// Bump the socket version when master options change: clients cannot reconfigure a running master.
const SOCKET_PREFIX: &str = "v2-";

fn control_path(dir: &Path) -> PathBuf {
    dir.join(format!("{SOCKET_PREFIX}%C"))
}

fn options() -> Vec<String> {
    let mut o: Vec<String> =
        ["-T", "-o", "BatchMode=yes", "-o", ALIVE_EVERY, "-o", ALIVE_MISSES].map(String::from).to_vec();
    if let Ok(dir) = control_dir() {
        o.extend([
            "-o".into(),
            "ControlMaster=auto".into(),
            "-o".into(),
            format!("ControlPath={}", control_path(&dir).display()),
            "-o".into(),
            "ControlPersist=10m".into(),
        ]);
    }
    o
}

/// `remote` run under the active mu profile there: agents keep their owner records in the profile's home, so
/// `start`, `list`, `connect`, `stop` and the rest must all name the same one.
fn under_profile(profile: Option<&str>, remote: &str) -> String {
    match profile {
        Some(p) => format!("export MU_PROFILE={}; {remote}", quote(p)),
        None => remote.to_string(),
    }
}

/// ssh's arguments for running `remote` (one command line for the remote shell) on `host`, under the active
/// mu profile.
pub fn argv(host: &str, remote: &str) -> Vec<String> {
    let mut a = options();
    a.extend([host.to_string(), under_profile(mu_common::paths::safe_profile().as_deref(), remote)]);
    a
}

fn forward_spec(port: u16, local: u16) -> String {
    format!("127.0.0.1:{local}:localhost:{port}")
}

/// The ssh calls that forward `127.0.0.1:LOCAL` to `localhost:PORT` on `host`: one that makes sure the master
/// connection is up (it may have expired), then the forward itself.
pub fn forward(host: &str, port: u16, local: u16) -> Result<Vec<Vec<String>>> {
    let mut add = options();
    add.extend(["-O".into(), "forward".into(), "-L".into(), forward_spec(port, local), host.to_string()]);
    Ok(vec![argv(host, "true"), add])
}

/// Fall back to the unversioned socket if cancellation fails: a live master need not own this forward.
pub fn unforward(host: &str, port: u16, local: u16, run: impl FnMut(Vec<String>) -> Result<String>) -> Result<()> {
    unforward_in(&control_dir()?, host, port, local, run)
}

fn unforward_in(
    dir: &Path,
    host: &str,
    port: u16,
    local: u16,
    mut run: impl FnMut(Vec<String>) -> Result<String>,
) -> Result<()> {
    // Let OpenSSH resolve %C with the real host configuration. Run the cancels without that configuration
    // so its LocalForward, RemoteForward or DynamicForward entries are not also cancelled.
    let config = run(vec![
        "-G".into(),
        "-T".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        format!("ControlPath={}", control_path(dir).display()),
        "--".into(),
        host.into(),
    ])?;
    let hash = config
        .lines()
        .find_map(|line| line.strip_prefix("controlpath "))
        .map(Path::new)
        .and_then(|path| path.strip_prefix(dir).ok())
        .and_then(Path::to_str)
        .and_then(|name| name.strip_prefix(SOCKET_PREFIX))
        .filter(|hash| hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("ssh did not resolve a control socket in the private directory")?;
    let current = dir.join(format!("{SOCKET_PREFIX}{hash}"));
    let mut cancel = |path: &Path| {
        let path = path.to_str().context("ssh control socket path is not UTF-8")?;
        if path.contains("${") {
            bail!("ssh control socket path contains a variable reference");
        }
        run(vec![
            "-F".into(),
            "/dev/null".into(),
            "-T".into(),
            "-o".into(),
            "BatchMode=yes".into(),
            "-S".into(),
            path.replace('%', "%%"),
            "-O".into(),
            "cancel".into(),
            "-L".into(),
            forward_spec(port, local),
            "--".into(),
            host.into(),
        ])
    };
    if let Err(current_error) = cancel(&current)
        && let Err(legacy_error) = cancel(&dir.join(hash))
    {
        bail!("current ssh master: {current_error:#}\nlegacy ssh master: {legacy_error:#}");
    }
    Ok(())
}

pub fn read(path: &str) -> String {
    format!("cat -- {}", quote(path))
}

pub fn write(path: &str) -> String {
    // Noclobber makes file creation exclusive; the guards also reject non-regular files and dangling symlinks.
    let script = r#"umask 077; mkdir -p -- "$(dirname -- "$1")" && [ ! -e "$1" ] && [ ! -L "$1" ] && cat > "$1""#;
    format!("sh -C -c {} sh {}", quote(script), quote(path))
}

/// `path` quoted for the remote shell, with a leading `~` left for it to expand.
fn quote_path(path: &str) -> String {
    match path.strip_prefix('~') {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~/{}", quote(rest.trim_start_matches('/'))),
        _ => quote(path),
    }
}

pub fn start(a: &StartAgent) -> String {
    let mut cmd = String::new();
    if let Some(dir) = &a.dir {
        cmd.push_str(&format!("cd {} && ", quote_path(dir)));
    }
    cmd.push_str("mu agent --detach");
    if let Some(m) = &a.model {
        cmd.push_str(&format!(" --model {}", quote(m)));
    }
    if let Some(id) = &a.resume {
        cmd.push_str(&format!(" --resume {}", quote(id)));
    } else if a.continue_latest {
        cmd.push_str(" -c");
    }
    cmd
}

pub fn list() -> String {
    "mu agent list --json".to_string()
}

pub fn watch() -> String {
    format!("{} --watch --remote", list())
}

/// `prefix` and `args`, each argument quoted for the remote shell.
fn with_args(prefix: &str, args: &[String]) -> String {
    args.iter().fold(prefix.to_string(), |s, a| format!("{s} {}", quote(a)))
}

pub fn status() -> String {
    "mu update --check --json".to_string()
}

pub fn update(args: &[String]) -> String {
    with_args("mu update", args)
}

pub fn restart(args: &[String]) -> String {
    format!("{} --json", with_args("mu agent restart", args))
}

pub fn connect(id: &str) -> String {
    format!("mu attach --stdio {}", quote(id))
}

pub fn host_stream() -> String {
    "mu host --stdio".to_string()
}

pub fn stop(id: &str) -> String {
    format!("mu agent stop {}", quote(id))
}

pub fn cancel(id: &str) -> String {
    format!("mu agent cancel {}", quote(id))
}

pub fn notify(id: &str) -> String {
    format!("mu notify {} -", quote(id))
}

/// A hint for ssh's stderr, when it says why the login failed.
pub fn hint(stderr: &str) -> Option<&'static str> {
    stderr.contains("Permission denied").then_some(
        "ssh runs with BatchMode=yes and cannot ask for a password: load your key into ssh-agent (ssh-add) or \
         set up key login for this host",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn quoting_survives_the_remote_shell() {
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(connect("a;rm -rf /"), "mu attach --stdio 'a;rm -rf /'");
        assert_eq!(host_stream(), "mu host --stdio");
    }

    #[test]
    fn start_builds_one_remote_command() {
        let a = StartAgent {
            resume: Some("abc".into()),
            dir: Some("/w/my repo".into()),
            model: Some("p/m".into()),
            ..Default::default()
        };
        assert_eq!(start(&a), "cd '/w/my repo' && mu agent --detach --model 'p/m' --resume 'abc'");
        let c = StartAgent { continue_latest: true, ..Default::default() };
        assert_eq!(start(&c), "mu agent --detach -c");
        let d = StartAgent { dir: Some("/w/x y".into()), ..Default::default() };
        assert_eq!(start(&d), "cd '/w/x y' && mu agent --detach");
    }

    #[test]
    fn a_home_relative_folder_is_expanded_by_the_remote_shell() {
        assert_eq!(quote_path("~"), "~");
        assert_eq!(quote_path("~/my repo"), "~/'my repo'");
        assert_eq!(quote_path("~/"), "~/''");
        assert_eq!(quote_path("~bob/x"), "'~bob/x'");
        assert_eq!(quote_path("/w/~"), "'/w/~'");
    }

    #[test]
    fn the_active_profile_goes_to_the_remote_mu() {
        assert_eq!(under_profile(None, "mu agent list --json"), "mu agent list --json");
        assert_eq!(
            under_profile(Some("wo rk"), "cd '/w' && mu agent --detach"),
            "export MU_PROFILE='wo rk'; cd '/w' && mu agent --detach"
        );
    }

    #[test]
    fn argv_never_prompts_and_shares_one_connection() {
        let a = argv("devbox", "mu agent list --json");
        assert_eq!(a[..3], ["-T", "-o", "BatchMode=yes"]);
        assert_eq!(a[3..7], ["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"], "a dead link ends");
        // The runner's own profile (MU_PROFILE) goes to the remote too; `the_active_profile_goes_to_the_remote_mu`
        // covers that line.
        let remote = under_profile(mu_common::paths::safe_profile().as_deref(), "mu agent list --json");
        assert_eq!(a[a.len() - 2..], ["devbox".to_string(), remote]);
        let dir = control_dir().unwrap();
        assert_eq!(
            a[7..a.len() - 2],
            [
                "-o".to_string(),
                "ControlMaster=auto".into(),
                "-o".into(),
                format!("ControlPath={}/v2-%C", dir.display()),
                "-o".into(),
                "ControlPersist=10m".into(),
            ]
        );
    }

    #[test]
    fn commands_and_forwards_use_a_new_socket_for_keepalives() {
        let legacy = format!("ControlPath={}/%C", control_dir().unwrap().display());
        let command = argv("devbox", "mu agent list --json");
        let path = command.iter().find(|arg| arg.starts_with("ControlPath=")).unwrap();
        assert_ne!(path, &legacy, "must not reuse a master without keepalives");

        for args in forward("devbox", 3000, 4001).unwrap() {
            assert!(args.contains(path));
        }
    }

    #[test]
    fn forwards_go_through_the_master_and_name_localhost_as_the_far_end() {
        let calls = forward("devbox", 3000, 4001).unwrap();
        assert_eq!(calls[0], argv("devbox", "true"));
        let add = &calls[1];
        assert_eq!(add[add.len() - 5..], ["-O", "forward", "-L", "127.0.0.1:4001:localhost:3000", "devbox"]);
    }

    #[test]
    fn cancel_tries_the_current_master_then_the_legacy_owner() {
        let dir = Path::new("/tmp/private");
        let hash = "0123456789abcdef0123456789abcdef01234567";
        let current = format!("/tmp/private/v2-{hash}");
        let legacy = format!("/tmp/private/{hash}");

        for (owner, expected) in [
            (Some(current.as_str()), vec![current.as_str()]),
            (Some(legacy.as_str()), vec![current.as_str(), legacy.as_str()]),
            (None, vec![current.as_str(), legacy.as_str()]),
        ] {
            let mut attempted = Vec::new();
            let result = unforward_in(dir, "devbox", 3000, 4001, |args| {
                if args[0] == "-G" {
                    assert!(attempted.is_empty());
                    assert!(args.iter().any(|arg| arg == "ControlPath=/tmp/private/v2-%C"));
                    return Ok(format!("host devbox\ncontrolpath {current}\n"));
                }
                assert_eq!(&args[..2], ["-F", "/dev/null"]);
                assert_eq!(&args[7..], ["-O", "cancel", "-L", "127.0.0.1:4001:localhost:3000", "--", "devbox"]);
                assert_eq!(args[5], "-S");
                let socket = &args[6];
                attempted.push(socket.clone());
                if Some(socket.as_str()) == owner {
                    Ok(String::new())
                } else {
                    bail!("port not forwarded on {socket}");
                }
            });
            assert_eq!(attempted.iter().map(String::as_str).collect::<Vec<_>>(), expected);
            match owner {
                Some(_) => result.unwrap(),
                None => {
                    let err = result.unwrap_err().to_string();
                    assert!(err.contains(&current) && err.contains(&legacy), "{err}");
                }
            }
        }
    }

    #[test]
    fn cancel_refuses_a_socket_outside_the_private_directory() {
        let err = unforward_in(Path::new("/tmp/private"), "devbox", 3000, 4001, |args| {
            assert_eq!(args[0], "-G", "must not run a cancellation");
            Ok("controlpath /tmp/other/v2-0123456789abcdef0123456789abcdef01234567\n".into())
        })
        .unwrap_err();
        assert!(err.to_string().contains("private directory"));
    }

    #[test]
    fn file_commands_quote_every_path() {
        assert_eq!(read("/a b/it's"), r"cat -- '/a b/it'\''s'");
        assert_eq!(stop("a'b"), r"mu agent stop 'a'\''b'");
        assert_eq!(cancel("a'b"), r"mu agent cancel 'a'\''b'");
        assert_eq!(notify("a'b"), r"mu notify 'a'\''b' -");
    }

    #[test]
    fn concurrent_writes_leave_only_the_successful_upload() {
        let t = mu_testutil::tmp();
        let race = r#"
            printf 'first\n' | sh -c "$1" & first=$!
            printf 'second\n' | sh -c "$1" & second=$!
            if wait "$first"; then printf 'first\n'; fi
            if wait "$second"; then printf 'second\n'; fi
        "#;
        for i in 0..16 {
            let path = t.path().join(format!("a folder/it's upload {i}"));
            let out = Command::new("sh").args(["-c", race, "sh", &write(path.to_str().unwrap())]).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            assert!(out.stdout == b"first\n" || out.stdout == b"second\n", "expected one success: {out:?}");
            assert_eq!(std::fs::read(path).unwrap(), out.stdout);
        }
    }

    #[test]
    fn write_does_not_follow_a_dangling_symlink() {
        let t = mu_testutil::tmp();
        let target = t.path().join("missing");
        let path = t.path().join("upload");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let out = Command::new("sh").args(["-c", &write(path.to_str().unwrap())]).output().unwrap();
        assert!(!out.status.success());
        assert_eq!(std::fs::read_link(path).unwrap(), target);
        assert!(!target.exists());
    }

    #[test]
    fn update_and_restart_quote_every_argument() {
        assert_eq!(update(&[]), "mu update");
        assert_eq!(update(&["--tag".into(), "v 1".into()]), "mu update '--tag' 'v 1'");
        assert_eq!(
            restart(&["--stale".into(), "--wait".into(), "5".into()]),
            "mu agent restart '--stale' '--wait' '5' --json"
        );
        assert_eq!(restart(&["a'b".into()]), r"mu agent restart 'a'\''b' --json");
    }

    #[test]
    fn the_control_directory_is_private_or_refused() {
        use std::os::unix::fs::PermissionsExt;
        let t = mu_testutil::tmp();
        let root = t.path().to_string_lossy().into_owned();
        let dir = control_dir_in(Some(root.as_str())).unwrap();
        assert_eq!(dir, t.path().join("mu-remote"));
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap(); // allow-exec-mode: directory
        let e = control_dir_in(Some(root.as_str())).unwrap_err().to_string();
        assert!(e.contains("is not private to you"), "{e}");
    }
}
