//! `mu render-system`: the system prompt or tool prompts of a fresh session, on stdout.

use super::setup::{self, Setup};
use crate::cli::Cli;
use crate::cli::select::{pick_model, pick_model_or_none};
use crate::workflow::deliver;
use anyhow::{Context as _, Result};
use mu_agent::agent::{self, Rendered};
use mu_agent::handle::{AgentSetup, Mode, render_fresh};
use mu_base::models::Thinking;
use mu_base::permissions::PermissionMode;
use mu_base::tool::ToolDef;
use std::io::Write;
use std::path::PathBuf;

#[derive(clap::Args)]
pub struct RenderArgs {
    /// Render what `mu -p` sends instead of what the interactive session sends.
    #[arg(short, long, alias = "headless")]
    print: bool,
    /// Model the session starts on, as `--model` takes it (default: the `default` role).
    #[arg(long)]
    model: Option<String>,
    /// Render this file in place of the bundled system prompt template; its placeholders are filled as usual.
    #[arg(long, value_name = "FILE")]
    system_prompt_template: Option<PathBuf>,
    /// Leave out context files (AGENTS.md, CLAUDE.md) and the list of nested ones.
    #[arg(long = "no-project", alias = "no-context")]
    no_project: bool,
    /// Leave out the skills listing.
    #[arg(long)]
    no_skills: bool,
    /// Leave out rules (RULES.md, APPEND_SYSTEM.md).
    #[arg(long)]
    no_rules: bool,
    /// Print every tool's description and parameter schema instead of the system prompt.
    #[arg(long)]
    tool_prompts: bool,
    /// Print only this tool's prompt instead (repeatable).
    #[arg(long, value_name = "NAME")]
    tool: Vec<String>,
    /// Also print an approximate token count of the output to stderr.
    #[arg(long)]
    tokens: bool,
}

pub fn run(cli: &Cli, args: RenderArgs) -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let template = args
        .system_prompt_template
        .as_ref()
        .map(|p| std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display())))
        .transpose()?;
    let mut loaded = setup::load(&cwd);
    let ctx = loaded.context_mut();
    if args.no_project {
        ctx.files.clear();
        ctx.nested.clear();
    }
    if args.no_skills {
        ctx.skills.clear();
    }
    if args.no_rules {
        ctx.rules.clear();
    }
    let Setup { cfgs, ctx, host, providers, notice_tx, mut notice_rx } = setup::build(&cwd, loaded);
    let selector = args.model.clone().or_else(|| cli.model.clone());
    let thinking = cli.thinking.as_deref().and_then(Thinking::parse);
    let pick = if args.print { pick_model } else { pick_model_or_none };
    let (model, thinking, thinking_source) = pick(&cfgs, &providers, selector, thinking)?;
    let mut run = agent::RunConfig {
        thinking_source,
        permission_mode: cli.permissions.as_deref().and_then(PermissionMode::parse),
        disable_task_model_override: std::env::var_os("MU_DISABLE_TASK_MODEL_OVERRIDE").is_some(),
        prompt_template: template,
        ..Default::default()
    };
    let mode = if args.print {
        run.excluded = agent::HEADLESS_EXCLUDED.to_vec();
        Mode::Headless
    } else {
        Mode::Tui
    };
    drop(notice_tx);
    let rt = mu_base::runtime::current_thread_runtime()?;
    let local = tokio::task::LocalSet::new();
    let rendered = local.block_on(&rt, async {
        let setup = AgentSetup {
            providers,
            plugins: host.clone(),
            ctx,
            model,
            thinking,
            deliver: deliver::detached_starter(),
            run,
            output_schema: None,
        };
        let rendered = render_fresh(setup, cwd, mode).await;
        host.shutdown_all().await;
        rendered
    });
    host.warnings.iter().for_each(|w| eprintln!("warning: {w}"));
    while let Ok(notice) = notice_rx.try_recv() {
        eprintln!("{notice}");
    }
    write_out(&args, &rendered)
}

fn write_out(args: &RenderArgs, rendered: &Rendered) -> Result<i32> {
    let out = &mut std::io::stdout().lock();
    let tokens = if args.tool_prompts || !args.tool.is_empty() {
        let tools = &rendered.tools;
        let unknown: Vec<&str> =
            args.tool.iter().map(String::as_str).filter(|n| tools.iter().all(|d| d.name != *n)).collect();
        if !unknown.is_empty() {
            let active: Vec<&str> = tools.iter().map(|d| d.name.as_str()).collect();
            eprintln!("mu: no tool named {} (tools: {})", unknown.join(", "), active.join(", "));
            return Ok(1);
        }
        let chosen: Vec<ToolDef> =
            tools.iter().filter(|d| args.tool.is_empty() || args.tool.contains(&d.name)).cloned().collect();
        let blocks: Vec<String> = chosen.iter().map(tool_block).collect::<Result<_>>()?;
        writeln!(out, "{}", blocks.join("\n\n"))?;
        mu_base::tool::tool_tokens(&chosen)
    } else {
        out.write_all(rendered.system.as_bytes())?;
        rendered.system_tokens()
    };
    if args.tokens {
        eprintln!("~{tokens} tokens");
    }
    Ok(0)
}

fn tool_block(d: &ToolDef) -> Result<String> {
    Ok(format!("# Tool: {}\n\n{}\n\n{}", d.name, d.description, serde_json::to_string_pretty(&d.schema)?))
}
