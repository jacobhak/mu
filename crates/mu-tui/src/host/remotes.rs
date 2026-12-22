//! `[remote.NAME]` administration. Only the `host` and `state_key` keys of the named entry are written; the rest
//! of the file is kept as it is. A check runs `mu remote check NAME` here, on the host, as `mu remote` does.
use super::local::Registry;
use super::{pending, ready};
use mu_base::config::{Configs, Edit, Setting, edit_config};
use mu_common::paths::Home;
use mu_front::host::remotes::{
    CheckRemote, CheckReply, ConfigFile, REMOTE_CHECK, REMOTE_REMOVE, REMOTE_SET, REMOTES, RemoteEntry, Remotes,
    RemoveRemote, Scope, SetRemote,
};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Longer than `mu remote check`'s own ten-second answer limit, so its message wins when ssh is merely slow.
const CHECK_LIMIT: Duration = Duration::from_secs(20);
const SUMMARY_MAX: usize = 300;

pub(super) fn register(r: &mut Registry) {
    r.add(REMOTES, |_, args| ready(args, |(): ()| Ok(read(&Home::from_env()))));
    r.add(REMOTE_SET, |_, args| ready(args, |a: SetRemote| write(&Home::from_env(), a)));
    r.add(REMOTE_REMOVE, |_, args| ready(args, |a: RemoveRemote| remove(&Home::from_env(), a)));
    r.add(REMOTE_CHECK, |_, args| {
        pending(args, |a: CheckRemote| async move {
            let home = Home::from_env();
            let name = a.validated()?.name;
            ensure_configured(&home, &name)?;
            Ok(run_check(&program(), &name, CHECK_LIMIT).await)
        })
    });
}

struct Files {
    shared: PathBuf,
    profile: Option<PathBuf>,
}

impl Files {
    fn of(home: &Home) -> Self {
        let mut files = home.config_files().into_iter();
        let shared = files.next().unwrap_or_else(|| home.config_path());
        Self { shared, profile: files.next() }
    }

    fn path(&self, scope: Scope) -> Result<&Path, String> {
        match scope {
            Scope::Shared => Ok(&self.shared),
            Scope::Profile => self.profile.as_deref().ok_or_else(|| {
                "This host runs without a profile, so its remotes live in the shared config.toml".into()
            }),
        }
    }

    /// Whether the file itself has a `[remote.NAME]` section, valid or not.
    fn defines(path: &Path, name: &str) -> bool {
        let (table, _) = mu_common::config::load(&[path.to_path_buf()]);
        table.get("remote").and_then(toml::Value::as_table).is_some_and(|t| t.contains_key(name))
    }

    fn defined_in(&self, name: &str) -> (bool, bool) {
        (Self::defines(&self.shared, name), self.profile.as_deref().is_some_and(|p| Self::defines(p, name)))
    }
}

fn read(home: &Home) -> Remotes {
    let files = Files::of(home);
    let config = Configs::load_in(home);
    let entries = config
        .mu
        .remote
        .iter()
        .map(|(name, r)| {
            let (in_shared, in_profile) = files.defined_in(name);
            RemoteEntry {
                name: name.clone(),
                host: r.host.clone(),
                state_key: r.state_key.clone(),
                scope: if in_profile { Scope::Profile } else { Scope::Shared },
                shadows_shared: in_profile && in_shared,
            }
        })
        .collect();
    let file = |scope, path: &Path| ConfigFile { scope, path: path.display().to_string(), exists: path.is_file() };
    let mut listed = vec![file(Scope::Shared, &files.shared)];
    listed.extend(files.profile.as_deref().map(|p| file(Scope::Profile, p)));
    Remotes {
        profile: home.profile().map(str::to_owned),
        files: listed,
        entries,
        warnings: config.warnings.into_iter().filter(|w| w.contains("remote") || w.ends_with("; ignored")).collect(),
    }
}

fn write(home: &Home, a: SetRemote) -> Result<(), String> {
    let a = a.validated()?;
    let files = Files::of(home);
    let (in_shared, in_profile) = files.defined_in(&a.name);
    let scope = a.scope.unwrap_or(if in_profile || (files.profile.is_some() && !in_shared) {
        Scope::Profile
    } else {
        Scope::Shared
    });
    let path = files.path(scope)?;
    match scope {
        Scope::Shared if in_profile => {
            return Err(format!(
                "`{}` is also set in this profile's config.toml, which overrides the shared one. Edit that entry.",
                a.name
            ));
        }
        Scope::Profile if in_shared && !in_profile && !a.allow_shadow => {
            return Err(format!(
                "`{}` is defined in the shared config.toml. Saving it for this profile would override it there.",
                a.name
            ));
        }
        _ => {}
    }
    let table = ["remote", a.name.as_str()];
    edit_config(
        path,
        &[
            Edit { table: &table, key: "host", value: Some(Setting::Str(&a.host)) },
            Edit { table: &table, key: "state_key", value: a.state_key.as_deref().map(Setting::Str) },
        ],
    )
}

fn remove(home: &Home, a: RemoveRemote) -> Result<(), String> {
    let a = a.validated()?;
    let files = Files::of(home);
    let (in_shared, in_profile) = files.defined_in(&a.name);
    let scope = a.scope.unwrap_or(if in_profile { Scope::Profile } else { Scope::Shared });
    let defined = match scope {
        Scope::Shared => in_shared,
        Scope::Profile => in_profile,
    };
    if !defined {
        return Err(format!("`{}` is not defined in that config.toml", a.name));
    }
    let table = ["remote", a.name.as_str()];
    edit_config(
        files.path(scope)?,
        &[Edit { table: &table, key: "state_key", value: None }, Edit { table: &table, key: "host", value: None }],
    )
}

fn ensure_configured(home: &Home, name: &str) -> Result<(), String> {
    if read(home).entries.iter().any(|e| e.name == name) {
        Ok(())
    } else {
        Err(format!("`{name}` is not a configured remote"))
    }
}

fn program() -> PathBuf {
    std::env::var_os("MU_BIN")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("mu"))
}

fn one_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    line.chars().take(SUMMARY_MAX).collect()
}

async fn run_check(program: &Path, name: &str, limit: Duration) -> CheckReply {
    let child = tokio::process::Command::new(program)
        .args(["remote", "check", name])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let failed = |summary: String| CheckReply { ok: false, summary };
    let child = match child {
        Ok(c) => c,
        Err(e) => return failed(format!("Could not run mu remote check: {e}")),
    };
    match tokio::time::timeout(limit, child.wait_with_output()).await {
        Err(_) => failed(format!("No answer from `{name}` in {} seconds", limit.as_secs())),
        Ok(Err(e)) => failed(format!("mu remote check failed: {e}")),
        Ok(Ok(out)) if out.status.success() => {
            CheckReply { ok: true, summary: one_line(&String::from_utf8_lossy(&out.stdout)) }
        }
        Ok(Ok(out)) => {
            let text = String::from_utf8_lossy(&out.stderr);
            let text = if text.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { text };
            failed(match one_line(&text) {
                s if s.is_empty() => "The check failed".into(),
                s => s,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(name: &str, host: &str, key: Option<&str>, scope: Option<Scope>) -> SetRemote {
        SetRemote { name: name.into(), host: host.into(), state_key: key.map(Into::into), scope, allow_shadow: false }
    }

    fn homes(tag: &str) -> (PathBuf, Home, Home) {
        let dir = std::env::temp_dir().join(format!("mu-remotes-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let shared = Home::at(&dir);
        let profile = shared.clone().with_profile(Some("mobile".into()));
        std::fs::create_dir_all(profile.profile_home()).unwrap();
        (dir, shared, profile)
    }

    #[test]
    fn edits_keep_other_config_and_touch_only_the_named_entry() {
        let (dir, shared, _) = homes("edit");
        let text = "# mine\n[agent]\nidle_stop = '10m' # keep\n\n[remote.a]\nhost = 'alpha'\n\n[remote.b]\nhost = 'beta'\nstate_key = '~/.ssh/b'\n";
        std::fs::write(shared.config_path(), text).unwrap();
        write(&shared, set("c", "gamma", Some("/keys/c"), None)).unwrap();
        write(&shared, set("a", "alpha2", None, None)).unwrap();
        let after = std::fs::read_to_string(shared.config_path()).unwrap();
        assert!(after.starts_with("# mine\n[agent]\nidle_stop = '10m' # keep\n"), "{after}");
        let listed = read(&shared);
        let by = |n: &str| listed.entries.iter().find(|e| e.name == n).unwrap().clone();
        assert_eq!((by("a").host, by("a").state_key), ("alpha2".into(), None));
        assert_eq!(
            (by("b").host, by("b").state_key.as_deref().map(str::to_owned)),
            ("beta".into(), Some("~/.ssh/b".into()))
        );
        assert_eq!(by("c").state_key.as_deref(), Some("/keys/c"));
        write(&shared, set("b", "beta", None, None)).unwrap();
        assert_eq!(read(&shared).entries.iter().find(|e| e.name == "b").unwrap().state_key, None);

        remove(&shared, RemoveRemote { name: "b".into(), scope: None }).unwrap();
        let after = std::fs::read_to_string(shared.config_path()).unwrap();
        assert!(after.contains("[remote.a]") && after.contains("[remote.c]") && after.contains("idle_stop"), "{after}");
        assert!(!after.contains("beta") && !after.contains("remote.b"), "{after}");
        assert_eq!(read(&shared).entries.len(), 2);
        assert!(remove(&shared, RemoveRemote { name: "b".into(), scope: None }).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_entries_are_refused_and_leave_the_file_alone() {
        let (dir, shared, _) = homes("invalid");
        let text = "[remote.a]\nhost = 'alpha'\n";
        std::fs::write(shared.config_path(), text).unwrap();
        for bad in [
            set("local", "h", None, None),
            set("-x", "h", None, None),
            set("n", "bad host", None, None),
            set("n", "-oProxyCommand=x", None, None),
            set("n", "h", Some("relative"), None),
        ] {
            assert!(write(&shared, bad).is_err());
        }
        assert_eq!(std::fs::read_to_string(shared.config_path()).unwrap(), text);
        assert!(write(&shared, set("n", "h", None, Some(Scope::Profile))).unwrap_err().contains("without a profile"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scopes_never_shadow_silently() {
        let (dir, shared, profile) = homes("scope");
        std::fs::write(shared.config_path(), "[remote.s]\nhost = 'shared-host'\nstate_key = '/k'\n").unwrap();
        assert_ne!(profile.config_path(), shared.config_path());
        let listed = read(&profile);
        assert_eq!(listed.profile.as_deref(), Some("mobile"));
        assert_eq!(listed.files.len(), 2);
        assert_eq!((listed.entries[0].scope, listed.entries[0].shadows_shared), (Scope::Shared, false));

        // Unscoped edit of a shared entry stays in the shared file.
        write(&profile, set("s", "shared-host2", Some("/k"), None)).unwrap();
        assert!(std::fs::read_to_string(shared.config_path()).unwrap().contains("shared-host2"));
        assert!(!profile.config_path().exists());
        // A new name goes to the profile; an explicit profile entry over a shared name needs consent.
        write(&profile, set("p", "profile-host", None, None)).unwrap();
        let err = write(&profile, set("s", "mine", None, Some(Scope::Profile))).unwrap_err();
        assert!(err.contains("shared config.toml"), "{err}");
        let mut allowed = set("s", "mine", None, Some(Scope::Profile));
        allowed.allow_shadow = true;
        write(&profile, allowed).unwrap();
        let listed = read(&profile);
        let s = listed.entries.iter().find(|e| e.name == "s").unwrap();
        assert_eq!((s.scope, s.shadows_shared, s.host.as_str()), (Scope::Profile, true, "mine"));
        assert_eq!(listed.entries.iter().find(|e| e.name == "p").unwrap().scope, Scope::Profile);
        // The shared one can no longer be edited behind the profile's back, but can be removed explicitly.
        assert!(write(&profile, set("s", "x", None, Some(Scope::Shared))).unwrap_err().contains("overrides"));
        remove(&profile, RemoveRemote { name: "s".into(), scope: None }).unwrap();
        assert_eq!(read(&profile).entries.iter().find(|e| e.name == "s").unwrap().host, "shared-host2");
        remove(&profile, RemoveRemote { name: "s".into(), scope: Some(Scope::Shared) }).unwrap();
        assert!(read(&profile).entries.iter().all(|e| e.name != "s"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("fake-mu");
        mu_testutil::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
        path
    }

    #[tokio::test]
    async fn a_check_reports_one_line_and_is_bounded() {
        let dir = std::env::temp_dir().join(format!("mu-remotes-{}-check", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let limit = Duration::from_secs(5);
        let ok = script(&dir, "echo \"$1 $2 $3: list ok, 2 agents\"; echo extra");
        assert_eq!(
            run_check(&ok, "dev", limit).await,
            CheckReply { ok: true, summary: "remote check dev: list ok, 2 agents".into() }
        );
        let bad = script(&dir, "echo 'ssh: Could not resolve hostname dev' >&2; exit 1");
        assert_eq!(
            run_check(&bad, "dev", limit).await,
            CheckReply { ok: false, summary: "ssh: Could not resolve hostname dev".into() }
        );
        let slow = script(&dir, r#"mkfifo "$0.pipe" && read -r answer < "$0.pipe""#);
        let timed_out = run_check(&slow, "dev", Duration::from_millis(100)).await;
        assert!(!timed_out.ok && timed_out.summary.contains("No answer"), "{timed_out:?}");
        assert!(!run_check(&dir.join("missing"), "dev", limit).await.ok);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_check_needs_a_configured_remote() {
        let (dir, shared, _) = homes("configured");
        std::fs::write(shared.config_path(), "[remote.a]\nhost = 'alpha'\n").unwrap();
        assert!(ensure_configured(&shared, "a").is_ok());
        assert!(ensure_configured(&shared, "b").unwrap_err().contains("not a configured remote"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
