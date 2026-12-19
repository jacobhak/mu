//! `mu dependencies`: the optional programs and data mu can use (omp, pi, Claude Code, Codex, Antigravity, the
//! prediction weights, MCP server commands), and installing them. The engine is `mu_deps`; `mu doctor` shares
//! its findings.

use super::approved;
use anyhow::Result;
use mu_base::dependencies::{Action, Dependency, Finding, Plan, PlanRequest, Severity, Step};
use mu_deps::{Cancel, Engine, Inputs};
use std::io::{IsTerminal, Write};

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// List every dependency and its state here. Downloads nothing. This is the default.
    List {
        /// Print one JSON array.
        #[arg(long)]
        json: bool,
    },
    /// Check the config against what is installed. Exit codes: 0 no errors, 1 something the config asks for does not work.
    Check {
        /// Print the findings as one JSON array.
        #[arg(long)]
        json: bool,
    },
    /// Download and install a dependency; the facts are shown first. ID is from `mu dependencies list`.
    Install {
        id: String,
        /// Approve without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Bring an installed dependency to the version mu pins.
    Update {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// Remove what mu installed for a dependency.
    Remove {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// Choose a dependency's gateway in `[gateway] plugin`.
    Activate {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}

pub fn run(cmd: Option<Cmd>) -> Result<i32> {
    let tty = std::io::stdin().is_terminal();
    let ask = || {
        if !tty {
            return None;
        }
        eprint!("Proceed? [y/N] ");
        std::io::stderr().flush().ok()?;
        let mut s = String::new();
        std::io::stdin().read_line(&mut s).ok()?;
        Some(s)
    };
    let inputs = mu_tui::host::dependencies::inputs(&std::env::current_dir()?);
    exec(&Engine::new(), &inputs, cmd.unwrap_or(Cmd::List { json: false }), &mut std::io::stdout(), &ask)
}

fn exec(
    engine: &Engine,
    inputs: &Inputs,
    cmd: Cmd,
    out: &mut dyn Write,
    ask: &dyn Fn() -> Option<String>,
) -> Result<i32> {
    match cmd {
        Cmd::List { json } => {
            let deps = engine.list(inputs);
            if json {
                writeln!(out, "{}", serde_json::to_string(&deps)?)?;
            } else {
                print_table(out, &deps)?;
            }
            Ok(0)
        }
        Cmd::Check { json } => report(out, &findings(engine, inputs), json),
        Cmd::Install { id, yes } => act(engine, inputs, Action::Install, id, yes, out, ask),
        Cmd::Update { id, yes } => act(engine, inputs, Action::Update, id, yes, out, ask),
        Cmd::Remove { id, yes } => act(engine, inputs, Action::Remove, id, yes, out, ask),
        Cmd::Activate { id, yes } => act(engine, inputs, Action::Activate, id, yes, out, ask),
    }
}

/// What `mu dependencies check` and `mu doctor` report.
pub(super) fn findings(engine: &Engine, inputs: &Inputs) -> Vec<Finding> {
    engine.diagnose(inputs)
}

/// Exit code of a set of findings: 1 when the config asks for something that does not work.
pub(super) fn exit_code(findings: &[Finding]) -> i32 {
    i32::from(findings.iter().any(|f| f.severity == Severity::Error))
}

pub(super) fn print_findings(out: &mut dyn Write, findings: &[Finding]) -> Result<()> {
    if findings.is_empty() {
        writeln!(out, "no problems")?;
    }
    for f in findings {
        writeln!(out, "{}: {}: {}", name(&f.severity), f.id, f.message)?;
        for fix in &f.fix {
            writeln!(out, "  fix: {fix}")?;
        }
    }
    Ok(())
}

fn report(out: &mut dyn Write, findings: &[Finding], json: bool) -> Result<i32> {
    if json {
        writeln!(out, "{}", serde_json::to_string(findings)?)?;
    } else {
        print_findings(out, findings)?;
    }
    Ok(exit_code(findings))
}

/// The serde name of a unit-variant enum (`ok`, `missing`, `error`).
fn name<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn print_table(out: &mut dyn Write, deps: &[Dependency]) -> Result<()> {
    let mut rows = vec![["ID", "STATE", "VERSION", "PIN", "ENABLED", "PATH / DETAIL"].map(String::from)];
    for d in deps {
        let pin = match (&d.pinned, &d.required) {
            (Some(p), _) => p.clone(),
            (None, Some(r)) => format!(">= {r}"),
            _ => "-".into(),
        };
        rows.push([
            d.id.clone(),
            name(&d.state),
            d.version.clone().unwrap_or_else(|| "-".into()),
            pin,
            if d.enabled { "yes" } else { "no" }.into(),
            d.detail.clone().or_else(|| d.path.clone()).unwrap_or_else(|| "-".into()),
        ]);
    }
    let width: Vec<usize> = (0..5).map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0)).collect();
    for r in &rows {
        let cells: Vec<String> = (0..5).map(|i| format!("{:<w$}", r[i], w = width[i])).collect();
        writeln!(out, "{}  {}", cells.join("  "), r[5])?;
    }
    Ok(())
}

fn print_plan(out: &mut dyn Write, p: &Plan) -> Result<()> {
    let f = &p.facts;
    writeln!(out, "{} {}:", p.action.name(), p.id)?;
    writeln!(out, "  host: {}", f.host)?;
    for (label, v) in [
        ("source", &f.source),
        ("pin", &f.pin),
        ("destination", &f.destination),
        ("verification", &f.verification),
        ("size", &f.size),
    ] {
        if let Some(v) = v {
            writeln!(out, "  {label}: {v}")?;
        }
    }
    writeln!(out, "  downloads: {}", if f.downloads { "yes" } else { "no" })?;
    for i in &f.impacts {
        writeln!(out, "  {i}")?;
    }
    Ok(())
}

fn act(
    engine: &Engine,
    inputs: &Inputs,
    action: Action,
    id: String,
    yes: bool,
    out: &mut dyn Write,
    ask: &dyn Fn() -> Option<String>,
) -> Result<i32> {
    let prepared = engine.plan(inputs, &PlanRequest { id, action }).map_err(anyhow::Error::msg)?;
    print_plan(out, &prepared.plan)?;
    let Some(op) = prepared.op.filter(|_| prepared.plan.runnable) else {
        writeln!(out, "mu runs no installer for {}; do it yourself:", prepared.plan.id)?;
        for g in &prepared.plan.guidance {
            writeln!(out, "  {g}")?;
        }
        return Ok(0);
    };
    out.flush()?;
    approved(yes, if yes { None } else { ask() })?;
    let result = engine.execute(&op, &Cancel::default(), &mut |step| {
        if let Step::Output(line) = step {
            let _ = writeln!(out, "{line}");
        }
    });
    match result {
        Ok(done) => {
            writeln!(out, "{done}")?;
            Ok(0)
        }
        Err(e) => {
            writeln!(out, "{} {} failed: {e}", action.name(), prepared.plan.id)?;
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> Option<Cmd> {
        match super::super::Cli::try_parse_from(std::iter::once("mu").chain(args.iter().copied())).unwrap().command {
            Some(super::super::Sub::Dependencies { cmd }) => cmd,
            _ => panic!("not `mu dependencies`"),
        }
    }

    #[test]
    fn list_is_the_default_and_actions_take_an_id_and_yes() {
        assert!(parse(&["dependencies"]).is_none());
        assert!(matches!(parse(&["dependencies", "list", "--json"]), Some(Cmd::List { json: true })));
        assert!(matches!(parse(&["dependencies", "check"]), Some(Cmd::Check { json: false })));
        assert!(matches!(
            parse(&["dependencies", "install", "pi", "--yes"]),
            Some(Cmd::Install { id, yes: true }) if id == "pi"
        ));
        for verb in ["update", "remove", "activate"] {
            assert!(parse(&["dependencies", verb, "omp"]).is_some());
        }
        assert!(super::super::Cli::try_parse_from(["mu", "dependencies", "install"]).is_err());
    }

    #[test]
    fn exit_code_is_one_only_for_errors() {
        let f = |severity| Finding { id: "x".into(), severity, message: "m".into(), fix: vec!["do it".into()] };
        assert_eq!(exit_code(&[]), 0);
        assert_eq!(exit_code(&[f(Severity::Warning), f(Severity::Info)]), 0);
        assert_eq!(exit_code(&[f(Severity::Warning), f(Severity::Error)]), 1);
        let mut out = Vec::new();
        print_findings(&mut out, &[f(Severity::Error)]).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "error: x: m\n  fix: do it\n");
        let mut out = Vec::new();
        print_findings(&mut out, &[]).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "no problems\n");
    }
}
