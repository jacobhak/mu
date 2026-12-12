//! The real CLI with private runtime commands and offline release manifests.
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn check_is_read_only_and_install_targets_only_the_requested_configured_runtime() {
    let dir = mu_testutil::tmp();
    let home = dir.path();
    let script = |name: &str, body: &str| {
        let path = home.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(
        "curl",
        r#"case "$*" in
 *api.github.com*/releases/latest*) printf '\n404';;
 *api.github.com*) printf '{}\n200';;
 *claude-code-releases/latest*) echo 2.10.0;;
 *manifests/*) echo '{"version":"1.0.0"}';;
 *) exit 1;; esac"#,
    );
    for name in ["claude", "agy"] {
        script(
            name,
            r#"case "$1" in
 --version) echo '2.9.9 (CLI)';;
 update) echo "${0##*/}" >> "$HOME/installed";;
 *) exit 2;; esac"#,
        );
    }
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mu"))
            .env_clear()
            .env("PATH", home)
            .env("HOME", home)
            .env("MU_HOME", home)
            .arg("update")
            .args(args)
            .output()
            .unwrap()
    };
    let check = || {
        let out = run(&["--check", "--json"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["runtimes"].clone()
    };
    assert_eq!(check(), serde_json::json!({}));
    fs::write(home.join("models.toml"), "[sets.main]\ndefault='claude-code/sonnet'\n").unwrap();
    fs::write(home.join("config.toml"), "[antigravity]\ncommand='agy'\n").unwrap();
    let tools = check();
    assert_eq!(tools["claude"]["status"], "available", "{tools}");
    assert_eq!(tools["antigravity"]["status"], "up_to_date");
    let marker = home.join("installed");
    assert!(!marker.exists());
    assert!(run(&["--runtime", "claude"]).status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "claude\n");
    assert!(run(&["--runtime", "antigravity"]).status.success());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "claude\nagy\n");
    fs::write(home.join("config.toml"), "[claude]\nenabled=false\n").unwrap();
    assert!(!run(&["--runtime", "claude"]).status.success());
}
