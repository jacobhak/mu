use super::*;
use mu_base::dependencies::Step;
use mu_testutil::{TempDir, write_executable};

const PINS_TOML: &str = "omp = \"2.0.0\"\npi = \"3.0.0\"\n";

struct Fixture {
    dir: TempDir,
    engine: Engine,
}

fn fixture() -> Fixture {
    let dir = mu_testutil::tmp();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let engine = Engine {
        config_path: home.join("config.toml"),
        mu_home: home.clone(),
        host: "testhost".into(),
        predict_bin: home.join("bin/mu-predict"),
        // Fetch scripts of the real shape: `<version> <dest>`; they write a program that reports the version.
        scripts: Scripts {
            omp: "printf '#!/bin/sh\\necho omp/%s\\n' \"$1\" > \"$2\"; chmod +x \"$2\"; echo fetched-omp".into(),
            pi: "printf '#!/bin/sh\\necho %s\\n' \"$1\" > \"$2\"; chmod +x \"$2\"; echo fetched-pi".into(),
        },
        pins: PINS_TOML.into(),
        platform: Some("linux-x64"),
        gateway_url: false,
        path: vec![home.join("path")],
    };
    Fixture { dir, engine }
}

impl Fixture {
    fn bin(&self, name: &str, body: &str) {
        write_executable(self.engine.mu_home.join("bin").join(name), format!("#!/bin/sh\n{body}\n"));
    }

    fn inputs(&self) -> Inputs {
        // Commands that exist nowhere, so the host's own claude/codex never leaks into a test.
        let gone = |n: &str| Runtime {
            enabled: true,
            used: true,
            command: Some(self.dir.path().join(n).display().to_string()),
            config_dir: None,
        };
        Inputs {
            claude: gone("no-claude"),
            codex: gone("no-codex"),
            antigravity: gone("no-agy"),
            config_dir: self.dir.path().to_path_buf(),
            ..Inputs::default()
        }
    }

    fn dep(&self, inp: &Inputs, id: &str) -> Dependency {
        self.engine.get(inp, id).unwrap()
    }

    fn run(&self, inp: &Inputs, id: &str, action: Action) -> Result<(Prepared, Vec<String>), String> {
        let prepared = self.engine.plan(inp, &PlanRequest { id: id.into(), action })?;
        let mut lines = Vec::new();
        let op = prepared.op.clone().ok_or("not runnable")?;
        self.engine
            .execute(&op, &Cancel::default(), &mut |s| {
                if let Step::Output(l) = s {
                    lines.push(l)
                }
            })
            .map(|_| (prepared, lines))
    }

    fn config(&self) -> String {
        std::fs::read_to_string(&self.engine.config_path).unwrap_or_default()
    }
}

#[test]
fn a_version_probe_rejects_excessive_output() {
    let f = fixture();
    f.bin("omp", "printf '1.2.3\\n%05000d' 1");
    assert_eq!(f.dep(&f.inputs(), "omp").state, State::Broken);
}

#[test]
fn a_pinned_dependency_is_missing_ok_behind_or_broken() {
    let f = fixture();
    let inp = f.inputs();
    let d = f.dep(&inp, "omp");
    assert_eq!((d.state, d.actions.clone()), (State::Missing, vec![Action::Install]));
    assert_eq!(d.pinned.as_deref(), Some("2.0.0"));
    f.bin("omp", "echo omp/2.0.0");
    assert_eq!(f.dep(&inp, "omp").state, State::Ok);
    assert_eq!(f.dep(&inp, "omp").version.as_deref(), Some("2.0.0"));
    f.bin("omp", "echo omp/1.0.0");
    let d = f.dep(&inp, "omp");
    assert_eq!((d.state, d.actions.contains(&Action::Update)), (State::Behind, true));
    f.bin("omp", "exit 3");
    let d = f.dep(&inp, "omp");
    assert_eq!(d.state, State::Broken);
    assert!(d.detail.unwrap().contains("did not answer"));
}

#[test]
fn a_copy_on_path_is_reported_and_neither_used_nor_activation() {
    let mut f = fixture();
    let on_path = f.dir.path().join("elsewhere");
    std::fs::create_dir_all(&on_path).unwrap();
    write_executable(on_path.join("omp"), "#!/bin/sh\necho omp/2.0.0\n");
    f.engine.path = vec![on_path.clone()];
    let d = f.dep(&f.inputs(), "omp");
    assert_eq!((d.state, d.enabled), (State::Missing, false));
    assert_eq!(d.elsewhere.as_deref(), Some(on_path.join("omp").to_str().unwrap()));
    assert!(d.detail.unwrap().contains("does not use or replace"));
    assert_eq!(f.engine.selected_gateway(&f.inputs()), None);
}

#[test]
fn the_gateway_is_the_explicit_choice_else_the_only_installed_backend() {
    let f = fixture();
    let mut inp = f.inputs();
    assert_eq!(f.engine.selected_gateway(&inp), None);
    f.bin("omp", "echo omp/2.0.0");
    assert_eq!(f.engine.selected_gateway(&inp).as_deref(), Some("gateway"));
    assert!(f.dep(&inp, "omp").enabled);
    f.bin("pi", "echo 3.0.0");
    assert_eq!(f.engine.selected_gateway(&inp), None, "two backends and no choice: none is guessed");
    assert!(!f.dep(&inp, "omp").enabled && !f.dep(&inp, "pi").enabled);
    assert!(f.dep(&inp, "pi").actions.contains(&Action::Activate));
    inp.gateway_plugin = Some("gateway-pi".into());
    assert!(f.dep(&inp, "pi").enabled && !f.dep(&inp, "omp").enabled);
}

#[test]
fn installing_the_first_backend_activates_it_without_config() {
    let f = fixture();
    let inp = f.inputs();
    let (prepared, lines) = f.run(&inp, "omp", Action::Install).unwrap();
    assert!(lines.contains(&"fetched-omp".to_string()));
    assert_eq!(f.dep(&inp, "omp").state, State::Ok);
    assert!(f.dep(&inp, "omp").enabled);
    assert_eq!(f.config(), "", "nothing is written when there is only one backend");
    let facts = prepared.plan.facts;
    assert_eq!(facts.pin.as_deref(), Some("2.0.0"));
    assert!(facts.downloads && facts.source.unwrap().ends_with("/v2.0.0/omp-linux-x64"));
    assert!(facts.verification.unwrap().contains("SHA-256"));
    assert!(facts.destination.unwrap().ends_with("bin/omp"));
    assert!(facts.impacts.iter().any(|i| i.contains("only one installed")));
    assert!(facts.impacts.iter().any(|i| i.contains("No billing route changes")));
    assert!(facts.host.starts_with("testhost"));
}

#[test]
fn a_second_backend_keeps_the_first_as_the_gateway_and_rolls_back_on_failure() {
    let mut f = fixture();
    let inp = f.inputs();
    f.run(&inp, "omp", Action::Install).unwrap();
    // A failing fetch writes nothing: the choice is taken back.
    let good = f.engine.scripts.pi.clone();
    f.engine.scripts.pi = "echo no network >&2; exit 7".into();
    let err = f.run(&inp, "pi", Action::Install).unwrap_err();
    assert!(err.contains("exit 7") && err.contains("no network"), "{err}");
    assert_eq!(f.config(), "");
    assert_eq!(f.dep(&inp, "pi").state, State::Missing);
    f.engine.scripts.pi = good;
    let (prepared, _) = f.run(&inp, "pi", Action::Install).unwrap();
    assert!(prepared.plan.facts.impacts.iter().any(|i| i.contains("gateway in use does not change")));
    assert!(f.config().contains("plugin = \"gateway\""), "{}", f.config());
    let chosen = Inputs { gateway_plugin: Some("gateway".into()), ..inp };
    assert!(f.dep(&chosen, "omp").enabled && !f.dep(&chosen, "pi").enabled);
}

#[test]
fn an_explicit_choice_is_preserved_by_install_update_and_remove() {
    let f = fixture();
    let inp = Inputs { gateway_plugin: Some("gateway-pi".into()), ..f.inputs() };
    f.bin("omp", "echo omp/1.0.0");
    let (p, _) = f.run(&inp, "omp", Action::Update).unwrap();
    assert!(p.plan.facts.impacts.iter().any(|i| i.contains("stays \"gateway-pi\"")));
    assert_eq!(f.config(), "");
    f.run(&inp, "pi", Action::Install).unwrap();
    assert_eq!(f.config(), "");
    let p = f.engine.plan(&inp, &PlanRequest { id: "pi".into(), action: Action::Remove }).unwrap();
    assert!(p.plan.facts.impacts.iter().any(|i| i.contains("stays in config.toml")));
    f.run(&inp, "pi", Action::Remove).unwrap();
    assert!(!f.engine.mu_home.join("bin/pi").exists());
}

#[test]
fn activation_writes_the_choice_and_keeps_the_rest_of_the_config() {
    let f = fixture();
    let inp = f.inputs();
    f.bin("omp", "echo omp/2.0.0");
    f.bin("pi", "echo 3.0.0");
    std::fs::write(&f.engine.config_path, "# mine\n[claude]\nenabled = false\n").unwrap();
    f.run(&inp, "pi", Action::Activate).unwrap();
    let c = f.config();
    assert!(c.contains("# mine") && c.contains("enabled = false") && c.contains("plugin = \"gateway-pi\""), "{c}");
}

#[test]
fn only_actions_the_catalog_allows_are_planned() {
    let f = fixture();
    let inp = f.inputs();
    let e = f.engine.plan(&inp, &PlanRequest { id: "omp".into(), action: Action::Remove }).unwrap_err();
    assert!(e.contains("not installed"), "{e}");
    assert!(f.engine.plan(&inp, &PlanRequest { id: "bash".into(), action: Action::Install }).is_err());
    assert!(f.engine.plan(&inp, &PlanRequest { id: "mcp:x".into(), action: Action::Install }).is_err());
}

#[test]
fn a_linked_program_is_never_replaced_or_removed() {
    let f = fixture();
    let inp = f.inputs();
    let theirs = f.dir.path().join("theirs-omp");
    write_executable(&theirs, "#!/bin/sh\necho omp/1.0.0\n");
    std::os::unix::fs::symlink(&theirs, f.engine.mu_home.join("bin/omp")).unwrap();
    let d = f.dep(&inp, "omp");
    assert!(!d.actions.contains(&Action::Update) && !d.actions.contains(&Action::Remove), "{:?}", d.actions);
    let e = f.engine.plan(&inp, &PlanRequest { id: "omp".into(), action: Action::Update }).unwrap_err();
    assert!(e.contains("mu leaves it alone"), "{e}");
}

#[test]
fn an_external_runtime_is_found_as_the_runtime_finds_it_and_guided_never_installed() {
    let f = fixture();
    let mut inp = f.inputs();
    let d = f.dep(&inp, "claude");
    assert_eq!((d.state, d.enabled), (State::Missing, true));
    assert!(d.detail.unwrap().contains("[claude] command"));
    assert!(d.guidance.iter().any(|g| g.contains("claude.ai/install.sh")));
    assert_eq!(d.actions, vec![Action::Install]);
    let p = f.engine.plan(&inp, &PlanRequest { id: "claude".into(), action: Action::Install }).unwrap();
    assert!(!p.plan.runnable && p.op.is_none() && !p.plan.facts.downloads);
    assert!(!p.plan.guidance.is_empty());
    // Too old, then fine, then not answering.
    let path = f.dir.path().join("claude-bin");
    write_executable(&path, "#!/bin/sh\necho '2.1.100 (Claude Code)'\n");
    inp.claude.command = Some(path.display().to_string());
    let d = f.dep(&inp, "claude");
    assert_eq!(d.state, State::Incompatible);
    assert!(d.detail.unwrap().contains("older than the 2.1.332"));
    write_executable(&path, "#!/bin/sh\necho '2.1.400 (Claude Code)'\n");
    let d = f.dep(&inp, "claude");
    assert_eq!((d.state, d.version.as_deref(), d.actions.len()), (State::Ok, Some("2.1.400"), 0));
    assert_eq!(d.auth.unwrap().state, "unchecked", "signing in is its own question");
    write_executable(&path, "#!/bin/sh\nexit 1\n");
    assert_eq!(f.dep(&inp, "claude").state, State::Broken);
}

#[test]
fn codex_and_antigravity_are_found_by_their_configured_commands() {
    let f = fixture();
    let mut inp = f.inputs();
    let codex = f.dir.path().join("codex-bin");
    write_executable(&codex, "#!/bin/sh\necho 'codex-cli 0.40.1'\n");
    inp.codex.command = Some(codex.display().to_string());
    assert_eq!(f.dep(&inp, "codex").version.as_deref(), Some("0.40.1"));
    inp.antigravity.enabled = false;
    assert!(!f.dep(&inp, "antigravity").enabled);
}

#[test]
fn mcp_commands_that_are_not_on_path_are_reported() {
    let mut f = fixture();
    f.engine.path = vec!["/bin".into(), "/usr/bin".into()];
    let mut inp = f.inputs();
    inp.mcp = vec![("gone".into(), "definitely-not-a-command".into()), ("here".into(), "sh".into())];
    let gone = f.dep(&inp, "mcp:gone");
    assert_eq!(gone.state, State::Missing);
    assert!(gone.detail.unwrap().contains("cannot start"));
    assert_eq!(f.dep(&inp, "mcp:here").state, State::Ok);
}

#[test]
fn the_prediction_weights_follow_the_plugins_own_check() {
    let f = fixture();
    let inp = f.inputs();
    assert_eq!(f.dep(&inp, SMOLLM).state, State::Broken, "no plugin, no check");
    f.bin("mu-predict", "echo 'not ready; run `mu predict setup smollm`'; exit 1");
    let d = f.dep(&inp, SMOLLM);
    assert_eq!(d.state, State::Missing);
    assert!(d.detail.unwrap().contains("not ready"));
    f.bin("mu-predict", "echo ready");
    let d = f.dep(&inp, SMOLLM);
    assert_eq!((d.state, d.enabled), (State::Ok, false));
    assert!(d.actions.contains(&Action::Activate));
    f.run(&inp, SMOLLM, Action::Activate).unwrap();
    assert!(f.config().contains("engine = \"smollm\""));
}

#[test]
fn the_weights_plan_names_what_is_downloaded_and_how_it_is_checked() {
    let f = fixture();
    f.bin("mu-predict", "echo 'not ready'; exit 1");
    let p = f.engine.plan(&f.inputs(), &PlanRequest { id: SMOLLM.into(), action: Action::Install }).unwrap();
    assert!(p.plan.facts.downloads && p.plan.facts.source.unwrap().contains("huggingface.co"));
    assert!(p.plan.facts.verification.unwrap().contains("SHA-256"));
    assert_eq!(
        p.op,
        Some(Operation::Setup { program: f.engine.predict_bin.clone(), args: vec!["setup".into(), "smollm".into()] })
    );
}

#[test]
fn cancelling_stops_a_running_fetch_and_reports_it() {
    let mut f = fixture();
    f.engine.scripts.omp = "echo started; exec tail -f /dev/null".into();
    let inp = f.inputs();
    let p = f.engine.plan(&inp, &PlanRequest { id: "omp".into(), action: Action::Install }).unwrap();
    let cancel = Cancel::default();
    let c = cancel.clone();
    let err = f
        .engine
        .execute(&p.op.unwrap(), &cancel, &mut |s| {
            if s == Step::Output("started".into()) {
                c.cancel();
            }
        })
        .unwrap_err();
    assert_eq!(err, "cancelled");
    assert!(!f.engine.mu_home.join("bin/omp").exists());
}

#[test]
fn removing_deletes_only_the_dependencys_own_files() {
    let f = fixture();
    let inp = f.inputs();
    f.bin("pi", "echo 3.0.0");
    std::fs::create_dir_all(f.engine.mu_home.join("bin/pi.pkg")).unwrap();
    f.bin("omp", "echo omp/2.0.0");
    f.run(&inp, "pi", Action::Remove).unwrap();
    assert!(!f.engine.mu_home.join("bin/pi").exists() && !f.engine.mu_home.join("bin/pi.pkg").exists());
    assert!(f.engine.mu_home.join("bin/omp").exists());
}

#[test]
fn doctor_flags_what_the_config_asks_for_and_nothing_else() {
    let mut f = fixture();
    f.engine.path = vec!["/bin".into(), "/usr/bin".into()];
    let mut inp = f.inputs();
    inp.claude.used = false;
    inp.codex.used = false;
    inp.antigravity.used = false;
    let diag = |f: &Fixture, inp: &Inputs| f.engine.diagnose(inp);
    assert_eq!(diag(&f, &inp), vec![], "an empty setup with nothing configured has no findings");

    inp.claude.used = true;
    let found = diag(&f, &inp);
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].id.as_str(), found[0].severity), ("claude", Severity::Error));
    assert!(found[0].fix.iter().any(|l| l.contains("claude.ai/install.sh")));
    inp.claude.used = false;

    inp.gateway_plugin = Some("gateway-pi".into());
    let found = diag(&f, &inp);
    assert_eq!(found[0].id, "pi");
    assert!(found[0].message.contains("not installed") && found[0].fix[0] == "mu dependencies install pi");

    inp.gateway_plugin = None;
    f.bin("omp", "echo omp/2.0.0");
    f.bin("pi", "echo 3.0.0");
    let found = diag(&f, &inp);
    assert_eq!(found.len(), 1);
    assert!(found[0].message.contains("no gateway is chosen"));
    assert_eq!(found[0].fix, vec!["mu dependencies activate omp", "mu dependencies activate pi"]);

    f.bin("omp", "echo omp/1.0.0");
    inp.gateway_plugin = Some("gateway".into());
    let found = diag(&f, &inp);
    assert_eq!((found[0].severity, found[0].fix[0].as_str()), (Severity::Warning, "mu dependencies update omp"));

    inp.mcp = vec![("srv".into(), "no-such-program".into())];
    inp.smollm = true;
    let ids: Vec<String> = diag(&f, &inp).into_iter().map(|d| d.id).collect();
    assert!(ids.contains(&"mcp:srv".to_string()) && ids.contains(&"smollm".to_string()), "{ids:?}");
}

#[test]
fn doctor_warns_when_configured_runtime_config_dir_does_not_exist() {
    let f = fixture();
    let claude_bin = f.dir.path().join("fake-claude");
    write_executable(&claude_bin, "#!/bin/sh\necho '2.1.337 (Claude Code)'\n");

    let mut inp = f.inputs();
    inp.codex.used = false;
    inp.antigravity.used = false;
    inp.claude.command = Some(claude_bin.display().to_string());
    let missing = f.dir.path().join("missing-claude-dir");
    inp.claude.config_dir = Some(missing.clone());

    let found = f.engine.diagnose(&inp);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].id.as_str(), found[0].severity), ("claude", Severity::Warning));
    assert!(found[0].message.contains(&missing.display().to_string()), "{found:?}");
    assert!(found[0].fix.iter().any(|l| l.contains("CLAUDE_CONFIG_DIR=")), "{found:?}");

    std::fs::create_dir_all(&missing).unwrap();
    assert_eq!(f.engine.diagnose(&inp), vec![]);
}

#[test]
fn the_embedded_pins_and_scripts_cover_both_tools() {
    for t in ["omp", "pi"] {
        assert!(pinned_in(PINS, t).is_some(), "{t}");
    }
    assert!(FETCH_OMP.contains("SHA256SUMS") && FETCH_PI.contains("SHA256SUMS"));
}

#[test]
fn version_lines_parse() {
    assert_eq!(parse_tool_version("omp/19.4.5\n").as_deref(), Some("19.4.5"));
    assert_eq!(parse_tool_version("1.8.0\n").as_deref(), Some("1.8.0"));
    assert_eq!(parse_tool_version("\n"), None);
    assert_eq!(probe::semver_in("2.1.332 (Claude Code)").as_deref(), Some("2.1.332"));
    assert_eq!(probe::semver_in("codex-cli 0.40.1").as_deref(), Some("0.40.1"));
    assert_eq!(probe::semver_in("agy v1.5.22").as_deref(), Some("1.5.22"));
    assert_eq!(probe::semver_in("no version"), None);
}
