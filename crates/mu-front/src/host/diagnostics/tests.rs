use super::*;
use std::fs;

const SHARED: &str = r#"
theme = "dark"
[provider.lab]
base_url = "https://lab.example/v1"
api_key = "sk-literal-secret-value"
key_env = "LAB_KEY"
[mcp.git]
command = "git-mcp"
args = ["--token", "ghp_abcdefghijklmnopqrstuvwxyz0123456789"]
[mcp.git.env]
GITHUB_PAT = "plain-looking-value"
FROM_ENV = "$HOME_TOKEN"
[mcp.remote]
url = "https://user:hunter2@mcp.example/sse"
[remote.devbox]
host = "devbox"
state_key = "~/.ssh/id_ed25519"
[web]
api_key = "!pass show search"
"#;

fn view() -> (tempfile_dir::Dir, ConfigView) {
    let dir = tempfile_dir::Dir::new();
    fs::write(dir.path().join("shared.toml"), SHARED).unwrap();
    fs::write(
        dir.path().join("profile.toml"),
        "theme = \"light\"\n[provider.lab]\nbase_url = \"https://lab2.example/v1\"\n",
    )
    .unwrap();
    let shared = dir.path().join("shared.toml");
    let profile = dir.path().join("profile.toml");
    let v = inspect(&[(Scope::Shared, shared.as_path()), (Scope::Profile, profile.as_path())]);
    (dir, v)
}

mod tempfile_dir {
    use std::path::{Path, PathBuf};
    pub struct Dir(PathBuf);
    impl Dir {
        pub fn new() -> Self {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let p = std::env::temp_dir().join(format!(
                "mu-config-inspect-{}-{}",
                std::process::id(),
                N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn entry<'a>(v: &'a ConfigView, section: &str, key: &str) -> &'a ConfigEntry {
    v.sections
        .iter()
        .find(|s| s.name == section)
        .and_then(|s| s.entries.iter().find(|e| e.key == key))
        .unwrap_or_else(|| panic!("{section}.{key} missing in {v:?}"))
}

#[test]
fn credentials_commands_and_urls_with_passwords_never_appear() {
    let (_dir, v) = view();
    let all = serde_json::to_string(&v).unwrap();
    for secret in ["sk-literal-secret-value", "ghp_abcdef", "plain-looking-value", "hunter2", "pass show search"] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }
    for (section, key) in [
        ("provider", "lab.api_key"),
        ("mcp", "git.args"),
        ("mcp", "git.env.GITHUB_PAT"),
        ("mcp", "remote.url"),
        ("web", "api_key"),
    ] {
        let e = entry(&v, section, key);
        assert!(e.hidden && e.value == HIDDEN, "{section}.{key}: {e:?}");
    }
}

#[test]
fn references_paths_and_plain_settings_stay_readable_with_the_file_that_set_them() {
    let (_dir, v) = view();
    assert_eq!(entry(&v, "mcp", "git.env.FROM_ENV").value, "\"$HOME_TOKEN\"");
    assert_eq!(entry(&v, "provider", "lab.key_env").value, "\"LAB_KEY\"");
    assert_eq!(entry(&v, "remote", "devbox.state_key").value, "\"~/.ssh/id_ed25519\"");
    let theme = entry(&v, "general", "theme");
    assert_eq!((theme.value.as_str(), theme.scope), ("\"light\"", Scope::Profile));
    let base = entry(&v, "provider", "lab.base_url");
    assert_eq!((base.value.as_str(), base.scope), ("\"https://lab2.example/v1\"", Scope::Profile));
    assert_eq!(entry(&v, "mcp", "git.command").scope, Scope::Shared);
    assert_eq!(v.files.len(), 2);
}

#[test]
fn a_file_that_does_not_parse_is_named_and_the_rest_still_shows() {
    let dir = tempfile_dir::Dir::new();
    let good = dir.path().join("good.toml");
    let bad = dir.path().join("bad.toml");
    fs::write(&good, "theme = \"dark\"\n").unwrap();
    fs::write(&bad, "token = \"sensitive incomplete string\n").unwrap();
    let v = inspect(&[(Scope::Shared, good.as_path()), (Scope::Profile, bad.as_path())]);
    assert_eq!(entry(&v, "general", "theme").value, "\"dark\"");
    assert!(v.warnings.iter().any(|w| w.contains("bad.toml")), "{:?}", v.warnings);
    assert!(!v.warnings.join(" ").contains("sensitive"));
}

#[test]
fn nested_credentials_and_command_arguments_do_not_leave_the_host() {
    let dir = tempfile_dir::Dir::new();
    let path = dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
        servers = [{ password = "sensitive nested value" }]
        [mcp.local]
        args = ["--password", "sensitive argument"]
        url = "https://example.org/?token=sensitive"
    "#,
    )
    .unwrap();
    let view = inspect(&[(Scope::Shared, &path)]);
    assert!(!serde_json::to_string(&view).unwrap().contains("sensitive"));
}

#[test]
fn long_values_are_cut() {
    let dir = tempfile_dir::Dir::new();
    let p = dir.path().join("c.toml");
    fs::write(&p, format!("note = \"{}\"\n", "x".repeat(1000))).unwrap();
    let v = inspect(&[(Scope::Shared, p.as_path())]);
    assert!(entry(&v, "general", "note").value.chars().count() <= VALUE_MAX + 1);
}
