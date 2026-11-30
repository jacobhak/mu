//! Spike: run mu's tools inside an unmodified Claude Code over its SDK control protocol.
mod exp;
mod prompt;
mod report;
mod server;
mod session;

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Clone, Copy, ValueEnum)]
enum Which {
    E1,
    E2,
    E3,
    E4,
    E5,
    All,
}

#[derive(Parser)]
#[command(about = "Claude Code as mu's runtime: scripted experiments E1-E5")]
struct Cli {
    experiment: Which,
    #[arg(long, default_value = "haiku")]
    model: String,
    /// Working directory of claude and of mu's tools (default: the current directory).
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// Where logs and summary.md go (default: <cwd>/target/claude-spike/<timestamp>).
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long, default_value = "claude")]
    claude: PathBuf,
    /// Leave CLAUDE_CODE_DISABLE_ATTACHMENTS unset.
    #[arg(long)]
    attachments: bool,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("mu-claude-spike: {e:#}");
            ExitCode::from(1)
        }
    }
}

fn run(cli: Cli) -> Result<bool> {
    let cwd = cli.cwd.unwrap_or_else(|| PathBuf::from(".")).canonicalize().context("--cwd")?;
    let out = match cli.out {
        Some(p) => p,
        None => cwd.join("target/claude-spike").join(jiff::Zoned::now().strftime("%Y%m%d-%H%M%S").to_string()),
    };
    std::fs::create_dir_all(&out)?;
    let out = out.canonicalize()?;
    let version = std::process::Command::new(&cli.claude)
        .arg("--version")
        .output()
        .with_context(|| format!("cannot run {} --version", cli.claude.display()))?;
    report::summary(
        &out,
        &format!(
            "# Claude Code runtime spike\n\n- claude: {}\n- model flag: {}\n- date: {}\n- attachments disabled: {}",
            String::from_utf8_lossy(&version.stdout).trim(),
            cli.model,
            jiff::Zoned::now().strftime("%Y-%m-%d %H:%M:%S %Z"),
            !cli.attachments,
        ),
    );
    let env = exp::Env { claude: cli.claude, model: cli.model, cwd, out, attachments: cli.attachments };
    let which = cli.experiment;
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    tokio::task::LocalSet::new().block_on(&rt, async move {
        let run: Vec<(&str, Which)> = match which {
            Which::All => {
                vec![("E1", Which::E1), ("E2", Which::E2), ("E3", Which::E3), ("E4", Which::E4), ("E5", Which::E5)]
            }
            Which::E1 => vec![("E1", which)],
            Which::E2 => vec![("E2", which)],
            Which::E3 => vec![("E3", which)],
            Which::E4 => vec![("E4", which)],
            Which::E5 => vec![("E5", which)],
        };
        let mut all_ok = true;
        for (name, w) in run {
            let r = match w {
                Which::E1 => exp::e1(&env).await,
                Which::E2 => exp::e2(&env).await,
                Which::E3 => exp::e3(&env).await,
                Which::E4 => exp::e4(&env).await,
                Which::E5 | Which::All => exp::e5(&env).await,
            };
            match r {
                Ok(ok) => all_ok &= ok,
                Err(e) => {
                    all_ok = false;
                    report::summary(&env.out, &format!("\n## {name} ERROR\n\n- {e:#}\n"));
                }
            }
        }
        Ok(all_ok)
    })
}
