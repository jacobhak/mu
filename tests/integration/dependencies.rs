//! `mu dependencies` and `mu doctor` through the real binary, in a private home with nothing on `PATH`.
use std::{fs, path::Path, process::Command, process::Output, process::Stdio};

fn mu(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mu"))
        .env_clear()
        .env("PATH", home)
        .env("HOME", home)
        .env("MU_HOME", home)
        .current_dir(home)
        .stdin(Stdio::null())
        .args(args)
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn fake_omp(home: &Path) {
    let pin = mu_deps::pinned_in(mu_deps::PINS, "omp").unwrap();
    fs::create_dir_all(home.join("bin")).unwrap();
    mu_testutil::write_executable(home.join("bin/omp"), format!("#!/bin/sh\necho omp/{pin}\n"));
}

#[test]
fn list_reports_the_installed_backend_as_the_enabled_gateway() {
    let dir = mu_testutil::tmp();
    fake_omp(&dir);
    let out = mu(&dir, &["dependencies", "list", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let deps: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let find = |id: &str| deps.as_array().unwrap().iter().find(|d| d["id"] == id).unwrap().clone();
    let omp = find("omp");
    assert_eq!((omp["state"].as_str(), omp["enabled"].as_bool()), (Some("ok"), Some(true)), "{omp}");
    let pi = find("pi");
    assert_eq!((pi["state"].as_str(), pi["enabled"].as_bool()), (Some("missing"), Some(false)), "{pi}");

    let table = text(&mu(&dir, &["dependencies"]).stdout);
    assert!(table.lines().next().unwrap().starts_with("ID"), "{table}");
    assert!(table.lines().any(|l| l.starts_with("omp") && l.contains("ok")), "{table}");
}

#[test]
fn install_shows_the_facts_and_without_approval_changes_nothing() {
    let dir = mu_testutil::tmp();
    let pin = mu_deps::pinned_in(mu_deps::PINS, "pi").unwrap();
    let out = mu(&dir, &["dependencies", "install", "pi"]);
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(!out.status.success());
    assert!(stderr.contains("approval needed: rerun with --yes after reading the text above"), "{stderr}");
    assert!(stdout.contains("github.com") && stdout.contains(&format!("v{pin}")), "{stdout}");
    assert!(stdout.contains(&dir.join("bin/pi").display().to_string()), "{stdout}");
    assert!(stdout.contains("SHA-256"), "{stdout}");
    assert!(stdout.contains("becomes the gateway at once"), "{stdout}");
    assert!(stdout.contains("downloads: yes"), "{stdout}");
    assert!(!dir.join("bin/pi").exists());
}

#[test]
fn remove_deletes_the_installed_backend_without_the_network() {
    let dir = mu_testutil::tmp();
    fake_omp(&dir);
    let out = mu(&dir, &["dependencies", "remove", "omp", "--yes"]);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    assert!(!dir.join("bin/omp").exists());
}

#[test]
fn an_external_tool_gets_guidance_and_nothing_changes() {
    let dir = mu_testutil::tmp();
    let out = mu(&dir, &["dependencies", "install", "claude"]);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", text(&out.stderr));
    assert!(stdout.contains("claude.ai/install.sh") && stdout.contains("mu runs no installer"), "{stdout}");
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0, "nothing is created");
}

#[test]
fn diagnostics_and_named_plans_do_not_start_unrelated_programs() {
    let dir = mu_testutil::tmp();
    let marker = dir.join("started");
    mu_testutil::write_executable(dir.join("codex"), "#!/bin/sh\n: > started\necho 1.0.0\n");
    for args in [&["doctor"][..], &["dependencies", "check"], &["dependencies", "install", "pi"]] {
        let _ = mu(&dir, args);
        assert!(!marker.exists(), "{args:?} started codex");
    }
    fs::write(dir.join("config.toml"), "[codex]\nenabled = true\n").unwrap();
    let out = mu(&dir, &["doctor"]);
    assert!(marker.exists(), "configured runtime was not checked: {}", text(&out.stdout));
}

#[test]
fn an_empty_home_has_no_gateway_or_runtime_to_probe() {
    let dir = mu_testutil::tmp();
    let out = mu(&dir, &["dependencies", "list", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let deps: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        deps.as_array().unwrap().iter().filter(|d| d["purpose"] == "gateway" && d["enabled"] == true).count(),
        0
    );
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0, "listing an empty home creates no files");
}

#[test]
fn doctor_explains_why_mu_print_needs_a_model_in_an_empty_home() {
    let dir = mu_testutil::tmp();
    let out = mu(&dir, &["doctor"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}{}", text(&out.stderr));
    assert!(!stdout.contains("no problems"), "{stdout}");
    for want in ["No default model", "/roles @default", "mu --model provider/model -p"] {
        assert!(stdout.contains(want), "{stdout}");
    }

    let out = mu(&dir, &["doctor", "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let finding = report["findings"].as_array().unwrap().iter().find(|f| f["id"] == "default-model").unwrap();
    assert_eq!(finding["severity"], "warning", "{report}");
    assert!(finding["fix"].as_array().unwrap().iter().any(|f| f.as_str().unwrap().contains("/roles @default")));
    assert_eq!(fs::read_dir(&*dir).unwrap().count(), 0, "doctor must not create files");

    let deps = mu(&dir, &["dependencies", "check"]);
    assert_eq!(deps.status.code(), Some(0));
    assert_eq!(text(&deps.stdout), "no problems\n");
    let print = mu(&dir, &["-p", "hello"]);
    assert_eq!(print.status.code(), Some(1));
    assert!(text(&print.stderr).contains("no model chosen"), "{}", text(&print.stderr));
}

#[test]
fn doctor_uses_the_active_model_set_in_the_selected_profile() {
    let dir = mu_testutil::tmp();
    let models = "[sets.main]\ndefault = \"anthropic/claude-sonnet-5-5\"\n";
    fs::write(dir.join("models.toml"), models).unwrap();
    let out = mu(&dir, &["doctor"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("no problems"), "{}", text(&out.stdout));

    let profile = dir.join("profiles/work");
    fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("models.toml"), format!("set = \"other\"\n{models}[sets.other]\n")).unwrap();
    let out = mu(&dir, &["--profile", "work", "doctor"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("No default model"), "{}", text(&out.stdout));
}

#[test]
fn the_only_installed_backend_is_the_gateway_without_a_config_file() {
    for (installed, absent) in [("pi", "omp"), ("omp", "pi")] {
        let dir = mu_testutil::tmp();
        let pin = mu_deps::pinned_in(mu_deps::PINS, installed).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        mu_testutil::write_executable(dir.join("bin").join(installed), format!("#!/bin/sh\necho {installed}/{pin}\n"));
        let out = mu(&dir, &["dependencies", "list", "--json"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let deps: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let find = |id: &str| deps.as_array().unwrap().iter().find(|d| d["id"] == id).unwrap();
        assert_eq!(find(installed)["enabled"], true, "{installed}: {}", find(installed));
        assert_eq!(find(absent)["enabled"], false, "{absent}: {}", find(absent));
    }
}
#[test]
fn doctor_fails_for_a_chosen_gateway_that_is_not_installed() {
    let dir = mu_testutil::tmp();
    fs::write(dir.join("config.toml"), "[gateway]\nplugin = \"gateway-pi\"\n").unwrap();
    let out = mu(&dir, &["doctor", "--json"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["gateway"], "gateway-pi");
    assert_eq!(report["mu_home"], dir.display().to_string());
    let findings = report["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| f["severity"] == "error"
            && f["fix"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().contains("mu dependencies install pi"))),
        "{report}"
    );
}
