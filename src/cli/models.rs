//! `mu models`: copy another tool's model setup into mu's own files. Source files are read-only.

use super::approved;
use anyhow::{Result, anyhow, bail};
use mu_base::config::{self, Configs};
use mu_base::model_config::{Import, RuntimeImport};
use mu_base::pi_import::PiPlan;
use mu_common::paths::Home;
use mu_provider::auth::store::Store;
use mu_provider::pi_import;
use mu_provider::provider::custom::Registry;
use std::io::{IsTerminal, Write};

#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum Source {
    Omp,
    Pi,
    ClaudeCode,
    Codex,
}

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Copy model settings into mu after listing what will be copied and what will not.
    /// From omp: model roles, presets, cycle order, limits and compaction thresholds.
    /// From pi: the default model and effort, custom endpoints, supported API keys, theme and
    /// hideThinkingBlock. From Claude Code and Codex: only the default model and compatible effort.
    /// OAuth logins and MCP servers are not copied.
    Import {
        /// Which tool to copy from; without this, choose between omp and pi.
        #[arg(long, value_enum)]
        from: Option<Source>,
        /// Copy without asking.
        #[arg(long)]
        yes: bool,
        /// For omp or pi, replace an existing models.toml, stored key, theme or display setting.
        /// A custom endpoint is never replaced.
        #[arg(long)]
        force: bool,
        /// List what would be copied from the selected tool without asking or writing anything.
        #[arg(long, requires = "from")]
        dry_run: bool,
    },
}

pub fn run(cmd: Cmd) -> Result<i32> {
    let tty = std::io::stdin().is_terminal();
    let read = |prompt: &str| {
        if !tty {
            return None;
        }
        eprint!("{prompt}");
        std::io::stderr().flush().ok()?;
        let mut s = String::new();
        std::io::stdin().read_line(&mut s).ok()?;
        Some(s)
    };
    match cmd {
        Cmd::Import { from, yes, force, dry_run } => {
            let ask = || read("Import? [y/N] ");
            let out = &mut std::io::stdout();
            if let Some(runtime) = match from {
                Some(Source::ClaudeCode) => Some(RuntimeImport::ClaudeCode),
                Some(Source::Codex) => Some(RuntimeImport::Codex),
                _ => None,
            } {
                if force {
                    bail!("--force is only available for omp and pi imports");
                }
                let preview = config::preview_runtime_import_in(&Home::from_env(), runtime);
                return exec_preview(&Configs::default(), &preview, yes, dry_run, out, &ask);
            }
            let omp = matches!(from, None | Some(Source::Omp)).then(config::omp_import).flatten();
            let pi = matches!(from, None | Some(Source::Pi)).then(config::pi_import).flatten();
            let source = choose(from, omp.is_some(), pi.is_some(), &|| read("Import from omp or pi? [omp/pi] "))?;
            match source {
                Source::Omp if dry_run && !force => {
                    let preview = config::preview_omp_import_in(&Home::from_env());
                    exec_preview(&Configs::default(), &preview, yes, dry_run, out, &ask)
                }
                Source::Omp if dry_run => {
                    let import = omp.ok_or_else(|| anyhow!(config::nothing_to_import()))?;
                    print_preview(out, &format!("Copy into {}:", config::models_path().display()), &import.lines)?;
                    Ok(0)
                }
                Source::Omp => exec(&Configs::default(), omp, yes, force, out, &ask),
                Source::Pi if dry_run => {
                    let plan = pi.ok_or_else(|| anyhow!(config::nothing_to_import_from_pi()))?;
                    let resolved = pi_import::resolve(&plan, &Registry::new(), &Store::new(), force);
                    print_preview(out, "Copy from pi into mu:", &resolved.lines)?;
                    Ok(0)
                }
                Source::Pi => exec_pi(&Configs::default(), pi, &Registry::new(), &Store::new(), yes, force, out, &ask),
                Source::ClaudeCode | Source::Codex => unreachable!(),
            }
        }
    }
}

/// `--from`, or the only tool with something to copy; with both, the answer to `ask`.
fn choose(from: Option<Source>, omp: bool, pi: bool, ask: &dyn Fn() -> Option<String>) -> Result<Source> {
    if let Some(s) = from {
        return Ok(s);
    }
    match (omp, pi) {
        (true, false) => Ok(Source::Omp),
        (false, true) => Ok(Source::Pi),
        (false, false) => bail!(
            "nothing to import: neither omp ({}) nor pi ({}) has setup mu can use",
            mu_common::paths::omp_agent_dir().display(),
            mu_common::paths::pi_agent_dir().display()
        ),
        (true, true) => match ask().as_deref().map(|a| a.trim().to_ascii_lowercase()).as_deref() {
            Some("omp") => Ok(Source::Omp),
            Some("pi") => Ok(Source::Pi),
            _ => bail!("both omp and pi have setup to import: pass --from omp or --from pi"),
        },
    }
}

fn print_preview(out: &mut impl Write, heading: &str, lines: &[String]) -> Result<()> {
    writeln!(out, "{heading}")?;
    for line in lines {
        writeln!(out, "  {line}")?;
    }
    out.flush()?;
    Ok(())
}

fn exec_preview(
    cfg: &Configs,
    preview: &config::ModelImportPreview,
    yes: bool,
    dry_run: bool,
    out: &mut impl Write,
    ask: &dyn Fn() -> Option<String>,
) -> Result<i32> {
    print_preview(out, &format!("Copy into {}:", preview.target().display()), &preview.lines)?;
    if dry_run {
        if preview.lines.is_empty() {
            writeln!(out, "  Nothing to import")?;
        }
        return Ok(0);
    }
    if !preview.can_apply() {
        bail!("nothing to import into models.toml");
    }
    approved(yes, if yes { None } else { ask() })?;
    preview.apply(cfg).map_err(|e| anyhow!(e))?;
    writeln!(out, "imported model settings into {}", preview.target().display())?;
    Ok(0)
}

/// pi: lists what would be copied and skipped, asks, then writes each part on its own.
#[allow(clippy::too_many_arguments)]
fn exec_pi(
    cfg: &Configs,
    plan: Option<PiPlan>,
    registry: &Registry,
    store: &Store,
    yes: bool,
    force: bool,
    out: &mut impl Write,
    ask: &dyn Fn() -> Option<String>,
) -> Result<i32> {
    let plan = plan.ok_or_else(|| anyhow!(config::nothing_to_import_from_pi()))?;
    let resolved = pi_import::resolve(&plan, registry, store, force);
    print_preview(out, "Copy from pi into mu:", &resolved.lines)?;
    if resolved.is_empty() {
        bail!("nothing to import: everything pi has is already in mu or cannot be copied (see above)");
    }
    approved(yes, if yes { None } else { ask() })?;
    let done = resolved.apply(cfg, registry, store, force);
    for l in &done.done {
        writeln!(out, "  {l}")?;
    }
    if !done.failed.is_empty() {
        bail!("imported only part of pi's setup; not written: {}", done.failed.join("; "));
    }
    writeln!(out, "imported pi's setup")?;
    Ok(0)
}

fn exec(
    cfg: &Configs,
    import: Option<Import>,
    yes: bool,
    force: bool,
    out: &mut impl Write,
    ask: &dyn Fn() -> Option<String>,
) -> Result<i32> {
    let import = import.ok_or_else(|| anyhow!(config::nothing_to_import()))?;
    config::check_import_target(force).map_err(|e| anyhow!(e))?;
    print_preview(out, &format!("Copy into {}:", config::models_path().display()), &import.lines)?;
    approved(yes, if yes { None } else { ask() })?;
    if let Err(e) = cfg.write_import(&import, force) {
        bail!(e);
    }
    writeln!(out, "imported omp's model config into {}", config::models_path().display())?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::model_config;
    use std::sync::Mutex;

    /// Tests that write `models.toml` and `config.toml` share one `MU_HOME`.
    static HOME: Mutex<()> = Mutex::new(());

    fn omp_import() -> Option<Import> {
        let (config, _) = model_config::parse(
            "set = \"main\"\n[sets.main]\ndefault = \"a/b\"\nsmol = \"c/d\"\n[sets.openai]\ndefault = \"o/p\"\n",
        );
        Some(Import { config, lines: vec!["set main: 2 roles".into(), "set openai: 1 roles".into()] })
    }

    fn run_in(cfg: &Configs, import: Option<Import>, force: bool, answer: Option<&str>) -> (Result<i32>, String) {
        let mut out = Vec::new();
        let a = answer.map(String::from);
        let r = exec(cfg, import, false, force, &mut out, &move || a.clone());
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn import_needs_approval_and_refuses_to_replace() {
        let _guard = HOME.lock().unwrap_or_else(|e| e.into_inner());
        let path = {
            mu_testutil::home();
            config::models_path()
        };
        let _ = std::fs::remove_file(&path);
        let cfg = Configs::default();

        let (r, text) = run_in(&cfg, omp_import(), false, None);
        assert!(r.unwrap_err().to_string().starts_with("approval needed"));
        assert!(text.contains("set main: 2 roles") && text.contains("set openai: 1 roles"), "{text}");
        assert!(!path.exists());

        let (r, _) = run_in(&cfg, None, false, Some("y"));
        assert!(r.unwrap_err().to_string().starts_with("nothing to import"));

        let (r, text) = run_in(&cfg, omp_import(), false, Some("y"));
        assert_eq!(r.unwrap(), 0);
        assert!(text.contains("imported omp's model config into"), "{text}");
        let (parsed, warnings) = model_config::parse(&std::fs::read_to_string(&path).unwrap());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(parsed.sets.keys().collect::<Vec<_>>(), ["main", "openai"]);
        assert_eq!(parsed.set.as_deref(), Some("main"));
        assert_eq!(cfg.role("smol").as_deref(), Some("c/d"));

        let (r, _) = run_in(&cfg, omp_import(), false, Some("y"));
        assert!(r.unwrap_err().to_string().contains("already exists"));
        let (r, _) = run_in(&cfg, omp_import(), true, Some("y"));
        assert_eq!(r.unwrap(), 0);
        let _ = std::fs::remove_file(&path);
    }

    const PI_SETTINGS: &str = r#"{"defaultProvider":"anthropic","defaultModel":"claude-opus-5-5","defaultThinkingLevel":"high","theme":"light"}"#;
    const PI_MODELS: &str = r#"{"providers":{"vllm":{"baseUrl":"https://v.example/v1","api":"openai-completions",
        "apiKey":"sk-test-vllm-1234","models":[{"id":"a"}]}}}"#;
    const PI_AUTH: &str = r#"{"anthropic":{"type":"api_key","key":"sk-test-ant-1234"},
        "openai-codex":{"type":"oauth","access":"sk-test-oauth-1234"}}"#;

    struct PiEnv {
        _guard: std::sync::MutexGuard<'static, ()>,
        dir: mu_testutil::TempDir,
        registry: Registry,
        store: Store,
    }

    fn pi_env() -> PiEnv {
        let guard = HOME.lock().unwrap_or_else(|e| e.into_inner());
        let home = mu_testutil::home();
        for f in ["models.toml", "config.toml"] {
            let _ = std::fs::remove_file(home.join(f));
        }
        let dir = mu_testutil::tmp();
        std::fs::create_dir_all(dir.join("pi")).unwrap();
        for (name, text) in [("settings.json", PI_SETTINGS), ("models.json", PI_MODELS), ("auth.json", PI_AUTH)] {
            std::fs::write(dir.join("pi").join(name), text).unwrap();
        }
        PiEnv {
            registry: Registry::at(dir.join("providers.toml")),
            store: Store::at(dir.join("auth.json")),
            _guard: guard,
            dir,
        }
    }

    fn run_pi(e: &PiEnv, force: bool, answer: Option<&str>) -> (Result<i32>, String) {
        let mut out = Vec::new();
        let a = answer.map(String::from);
        let plan = Some(mu_base::pi_import::plan(&e.dir.join("pi")));
        let r = exec_pi(&Configs::default(), plan, &e.registry, &e.store, false, force, &mut out, &move || a.clone());
        (r, String::from_utf8(out).unwrap())
    }

    #[test]
    fn pi_import_lists_asks_writes_and_leaks_no_key() {
        let e = pi_env();
        let (r, text) = run_pi(&e, false, None);
        assert!(r.unwrap_err().to_string().starts_with("approval needed"));
        for want in [
            "set main: default = anthropic/claude-opus-5-5:high",
            "custom endpoint `vllm`: https://v.example/v1, 1 models, key: stored key",
            "API key `anthropic`: stored key",
            "theme: catppuccin-latte (pi: light)",
            "OAuth logins are never copied",
        ] {
            assert!(text.contains(want), "{want}\n{text}");
        }
        assert!(!text.contains("sk-test"), "{text}");
        assert!(!config::models_path().exists() && !e.registry.path().exists() && !e.store.path().exists());

        let (r, text) = run_pi(&e, false, Some("y"));
        assert_eq!(r.unwrap(), 0);
        assert!(text.contains("imported pi's setup") && !text.contains("sk-test"), "{text}");
        assert_eq!(e.registry.snapshot().unwrap().keys().collect::<Vec<_>>(), ["vllm"]);
        assert_eq!(e.store.get("anthropic").unwrap().key.as_deref(), Some("sk-test-ant-1234"));
        assert_eq!(e.store.get("vllm").unwrap().key.as_deref(), Some("sk-test-vllm-1234"));
        assert!(!e.store.has("openai-codex"));
        let (models, _) = model_config::parse(&std::fs::read_to_string(config::models_path()).unwrap());
        assert_eq!(models.sets["main"]["default"], "anthropic/claude-opus-5-5:high");

        // Everything is in mu now: a second run has nothing to do, and --force still keeps the endpoint.
        let (r, text) = run_pi(&e, false, Some("y"));
        assert!(r.unwrap_err().to_string().starts_with("nothing to import"), "{text}");
        e.store.set("anthropic", mu_provider::auth::store::Entry::literal("sk-test-mine-1234")).unwrap();
        let (r, text) = run_pi(&e, true, Some("y"));
        assert_eq!(r.unwrap(), 0, "{text}");
        assert_eq!(e.store.get("anthropic").unwrap().key.as_deref(), Some("sk-test-ant-1234"));
        assert!(text.contains("skipped pi provider `vllm`") && !text.contains("sk-test"), "{text}");
    }

    #[test]
    fn pi_import_without_pi_setup_is_nothing() {
        let e = pi_env();
        let mut out = Vec::new();
        let r = exec_pi(&Configs::default(), None, &e.registry, &e.store, true, false, &mut out, &|| None);
        assert!(r.unwrap_err().to_string().starts_with("nothing to import: pi has no"));
    }

    #[test]
    fn runtime_dry_run_shows_the_model_without_asking_or_writing() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        let file = dir.join("config.toml");
        std::fs::write(&file, "model = 'gpt-5.3-codex'\nmodel_reasoning_effort = 'xhigh'").unwrap();
        let preview = config::preview_runtime_import_file_in(&home, RuntimeImport::Codex, &file);
        let cfg = Configs::default();
        let mut out = Vec::new();
        assert_eq!(exec_preview(&cfg, &preview, false, true, &mut out, &|| panic!("dry run asked")).unwrap(), 0);
        assert!(String::from_utf8(out).unwrap().contains("codex/gpt-5.3-codex:xhigh"));
        assert!(!home.mu_home().exists());

        let err = exec_preview(&cfg, &preview, false, false, &mut Vec::new(), &|| None).unwrap_err();
        assert!(err.to_string().starts_with("approval needed"));
        assert!(!home.mu_home().exists());
    }

    #[test]
    fn source_choice() {
        let no = || None;
        let say = |s: &'static str| move || Some(format!("{s}\n"));
        assert_eq!(choose(Some(Source::Pi), true, true, &no).unwrap(), Source::Pi);
        assert_eq!(choose(None, true, false, &no).unwrap(), Source::Omp);
        assert_eq!(choose(None, false, true, &no).unwrap(), Source::Pi);
        assert!(choose(None, false, false, &no).unwrap_err().to_string().starts_with("nothing to import: neither omp"));
        assert_eq!(choose(None, true, true, &say("pi")).unwrap(), Source::Pi);
        assert_eq!(choose(None, true, true, &say(" OMP ")).unwrap(), Source::Omp);
        for ask in [&no as &dyn Fn() -> Option<String>, &say("maybe")] {
            assert!(choose(None, true, true, ask).unwrap_err().to_string().contains("--from omp or --from pi"));
        }
    }
}
