//! The front ends. `run` decides the `Mode` once from the command line, sets up one agent, and hands
//! it to that mode's function.

mod acp;
pub mod attach;
pub mod detach;
mod headless;
pub mod host;
mod hosted;
pub mod migration;
pub mod render;
mod serve;
pub mod setup;
mod signals;
mod state;
#[cfg(test)]
mod unlock;

use crate::cli::select::{agent_selector, pick_model, pick_model_or_none};
use crate::cli::{Cli, SchemaMode};
use crate::workflow::{deliver, plans_cli::PlanRun};
use anyhow::{Result, anyhow, bail};
use mu_agent::agent;
use mu_agent::handle::{AgentSetup, build_agent};
use mu_base::permissions::PermissionMode;
use mu_base::{events, models, schema};
use mu_common::paths;
use mu_session::session::{inbox, list, owner};
use mu_tools::{context, plugin};
use mu_tui::app::{MoveRequest, RunOutcome};
use serde_json::Value;
use setup::{Setup, spawn_notice_printer};
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// What this process does, with the data only that mode has. Decided once, from the command line.
enum Mode {
    /// The interactive TUI.
    Tui { pick_session: bool },
    /// `-p PROMPT`, or `mu plan new|refine|approve`: a headless run that starts from one command.
    Print(PrintRun),
    /// `--headless`: one subagent task read from stdin, NDJSON on stdout.
    Subagent { task: Value },
    /// `mu agent`: the agent with no terminal, serving a client over a Unix socket.
    Agent { resumed: bool },
}

/// Schema mismatches a `-p --output-schema` run's `yield` rejects before taking the data as invalid.
const SCHEMA_RETRIES: u32 = 3;
const YIELD_ERROR_LIMIT: u32 = 6;

struct PrintRun {
    first: events::Command,
    expect_park: bool,
    max_cost: Option<f64>,
    /// Set when `--output-schema` asks for a structured result.
    schema: Option<SchemaMode>,
}

/// A mode whose signal handlers are installed.
enum Armed {
    Tui { pick_session: bool },
    Print { run: PrintRun, stop: UnboundedReceiver<()> },
    Subagent { task: Value },
    Agent { resumed: bool },
}

impl Mode {
    /// `task` is the subagent task, read exactly when `--headless` is set; `agent` is `mu agent`.
    fn of(cli: &Cli, plan: Option<PlanRun>, task: Option<Value>, agent: bool, resumed: bool) -> Self {
        if agent {
            Self::Agent { resumed }
        } else if let Some(task) = task {
            Self::Subagent { task }
        } else if let Some(prompt) = &cli.print {
            Self::Print(PrintRun {
                first: events::Command::Prompt(prompt.clone().into()),
                expect_park: false,
                max_cost: cli.max_cost,
                schema: cli.output_schema.as_ref().map(|_| cli.output_schema_mode.unwrap_or_default()),
            })
        } else if let Some(r) = plan {
            Self::Print(PrintRun { first: r.first, expect_park: r.expect_park, max_cost: None, schema: None })
        } else {
            Self::Tui { pick_session: matches!(cli.resume, Some(None)) && !cli.continue_latest }
        }
    }

    /// Whether `of` gives the TUI, before the task is read.
    fn interactive(cli: &Cli, plan: bool) -> bool {
        !cli.headless && cli.print.is_none() && !plan
    }

    /// The agent's own mode: only the TUI and `mu agent` keep background jobs and `mu notify` delivery.
    fn agent_mode(&self) -> mu_agent::handle::Mode {
        match self {
            Self::Tui { .. } | Self::Agent { .. } => mu_agent::handle::Mode::Tui,
            _ => mu_agent::handle::Mode::Headless,
        }
    }

    /// The kind the session's owner record names.
    fn run_kind(&self) -> owner::RunKind {
        match self {
            Self::Tui { .. } => owner::RunKind::Tui,
            Self::Agent { .. } => owner::RunKind::Agent,
            Self::Subagent { .. } => owner::RunKind::Subagent,
            Self::Print(_) => owner::RunKind::Print,
        }
    }

    /// Installs the handlers the mode promises in the session's owner record. Before the agent task
    /// can create or lock a session: an owner record that says `print_run` promises SIGUSR1 stops
    /// the run instead of killing it.
    fn arm(self) -> std::io::Result<Armed> {
        Ok(match self {
            Self::Tui { pick_session } => Armed::Tui { pick_session },
            Self::Print(run) => Armed::Print { run, stop: signals::print_run_stop()? },
            Self::Subagent { task } => Armed::Subagent { task },
            Self::Agent { resumed } => Armed::Agent { resumed },
        })
    }
}

/// Runs the front end `cli` asks for. `plan` is the first step of a `mu plan` command, if that is what ran.
pub fn run(cli: &Cli, plan: Option<PlanRun>) -> Result<i32> {
    run_as(cli, plan, false, None)
}

/// `mu session open ID`: the TUI on a session that, while no process holds it, is only read until a
/// message is sent.
pub fn open(cli: &Cli, id: std::path::PathBuf) -> Result<i32> {
    run_as(cli, None, false, Some(id))
}

/// The agent was started by `mu agent --detach`: it ignores SIGHUP and moves its stdout to its log.
pub fn mark_detached() {
    serve::DETACHED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// `mu agent`: the agent of a session, with no terminal.
pub fn run_agent(cli: &Cli) -> Result<i32> {
    run_as(cli, None, true, None)
}

fn run_as(cli: &Cli, plan: Option<PlanRun>, agent: bool, open: Option<std::path::PathBuf>) -> Result<i32> {
    let cli_thinking = cli.thinking.as_deref().and_then(models::Thinking::parse);
    let permissions = cli.permissions.as_deref().and_then(PermissionMode::parse);
    let context_limit = cli.context_limit.as_deref().map(|v| v == "max");
    if cli.acp {
        return acp::run(cli.model.clone(), cli_thinking, permissions, context_limit);
    }
    if let Some(command) = &cli.attach {
        return attach::run(attach::Link::new(&paths::Home::from_env(), command.clone(), cli.state_key.clone()), false);
    }
    // `terminal`: the TUI. `interactive`: someone can answer a question or an approval, here or
    // through a client (the TUI and `mu agent`).
    let terminal = Mode::interactive(cli, plan.is_some()) && !agent;
    let interactive = terminal || agent;
    if matches!(cli.resume, Some(None)) && !terminal {
        bail!(
            "--resume without a session opens the session picker, which needs the interactive mode; pass a session id or path"
        );
    }
    let mut cwd = std::env::current_dir()?;
    let mut view = match &open {
        Some(id) => match list::find(&cwd, id) {
            Ok(f) => Some(cwd.join(f)),
            Err(e) => bail!("{e}"),
        },
        None => None,
    };
    // `open` runs where the session last worked, not where it was typed.
    let mut gone = None;
    if let Some(path) = &view
        && let Some(dir) = list::last_cwd(path).or_else(|| list::header_cwd(path))
    {
        if dir.is_dir() {
            std::env::set_current_dir(&dir)?;
            cwd = dir;
        } else {
            gone = Some(dir);
        }
    }
    let mut resume = if open.is_some() { None } else { find_resume(cli, &cwd)? };
    // A held session is taken or refused as `--resume` does; a wire between UI and agent cannot claim.
    // Changing the context limit also requires opening the session for writes.
    if view.as_ref().is_some_and(|p| {
        context_limit.is_some() || mu_base::wire::loopback_on() || !matches!(owner::owner(p), owner::Owner::Free)
    }) {
        // Reading is harmless without its directory (the first message is refused), resuming is not.
        if let Some(dir) = &gone {
            bail!("the session's directory {} no longer exists", dir.display());
        }
        resume = view.take();
    }
    // Read before anything starts, so a bad schema costs nothing.
    let cli_schema = cli.output_schema.as_deref().map(crate::cli::output_schema).transpose()?;
    let mut loaded = setup::load(&cwd);
    // Read before the plugin host exists: the agent limits which MCP servers it has.
    let mut agent_def = named_agent(cli, loaded.context())?;
    let task = if cli.headless {
        let (payload, def) = read_task(loaded.context())?;
        if def.is_some() {
            agent_def = def;
        }
        Some(payload)
    } else {
        None
    };
    let scope =
        if cli.no_tools { Some(Vec::new()) } else { mcp_scope(loaded.configs(), agent_def.as_ref(), task.as_ref()) };
    loaded.set_mcp_scope(scope);
    let Setup { cfgs, ctx, host, providers, notice_tx, notice_rx } = setup::build(&cwd, loaded);
    // Before anything reads a credential: a sealed store opens only with the key.
    if agent {
        state::start(&cfgs.mu.agent, &paths::profile_home()).map_err(|e| anyhow!("mu agent: {e}"))?;
    }
    if terminal && cfgs.mu.update.check {
        // Background release check at most once a day; silent when offline or on a dev build.
        let tx = notice_tx.clone();
        std::thread::spawn(move || {
            if let Some(n) = crate::update::startup_notice() {
                let _ = tx.send(n);
            }
        });
    }

    // `task` with `resume`: the subagent continues an earlier session of its parent.
    let task_resume = task.as_ref().and_then(|t| t["resume"].as_str()).map(std::path::PathBuf::from);
    if task_resume.is_some() {
        resume = task_resume.clone();
    }
    let sel = select_model(cli, &cfgs, agent_def.as_ref(), task.as_ref())?;
    let def_thinking = agent_def.as_ref().and_then(|d| d.thinking.as_deref()).and_then(models::Thinking::parse);
    let role_sel = sel.clone();
    let level = cli_thinking.or(def_thinking);
    let mut deferred_model = None;
    let (spec, thinking, thinking_source) = if interactive {
        match pick_model_or_none(&cfgs, &providers, sel.clone(), level) {
            // A locked agent cannot read the key store yet: it starts with no model and takes this one
            // once a client has unlocked it.
            Err(e) if agent && is_locked(&e) => {
                deferred_model = crate::cli::select::selector_provenance(&cfgs, sel.as_deref());
                let source = level.map_or(agent::ThinkingSource::Default, |_| agent::ThinkingSource::User);
                (models::ModelSpec::unselected(), level.unwrap_or(models::Thinking::Medium), source)
            }
            picked => picked?,
        }
    } else {
        pick_model(&cfgs, &providers, sel, level)?
    };
    // The one reader of stdin, from here on: the parent's steering and approval lines for the subagent run.
    let lines = if task.is_some() { spawn_reader() } else { tokio::sync::mpsc::unbounded_channel().1 };
    let initial_model = spec.id.clone();

    if terminal && !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        bail!("mu: interactive mode needs a terminal; use -p");
    }
    if let (true, Some(p)) = (interactive, &resume) {
        // As `mu take`, asked first when there is a terminal to ask on: a `-p` run that has the session
        // is stopped after its current step.
        if let Some(code) = crate::workflow::take::release(p, "mu", terminal)? {
            return Ok(code);
        }
    }

    let mut run = agent::RunConfig {
        exit_on_resume_failure: cli.print.is_some() || task_resume.is_some(),
        pin_model: (cli.model.is_some() || task.as_ref().is_some_and(|t| t["model"].is_string()))
            && (resume.is_some() || view.is_some()),
        model_selector: crate::cli::select::selector_provenance(&cfgs, role_sel.as_deref()),
        thinking_source,
        pin_thinking: cli_thinking.is_some() && (resume.is_some() || view.is_some()),
        permission_mode: permissions,
        no_tools: cli.no_tools,
        disable_task_model_override: std::env::var_os("MU_DISABLE_TASK_MODEL_OVERRIDE").is_some(),
        ..Default::default()
    };
    if let Some(p) = &task {
        apply_task(&mut run, p, &cfgs);
    }
    drop(notice_tx);
    if let Some(d) = &agent_def {
        apply_agent(&mut run, d);
    }
    if cli_schema.is_some() {
        run.schema_retries = Some(SCHEMA_RETRIES);
        run.yield_error_limit = Some(YIELD_ERROR_LIMIT);
    }
    let output_schema = cli_schema.or_else(|| task.as_ref().and_then(|p| task_output_schema(p, agent_def.as_ref())));
    if let Some(s) = &output_schema {
        require_output_schema(&mut run, s)?;
    }
    if !interactive {
        // No one can answer or approve in a headless run, or see a chart or a gallery.
        for tool in agent::HEADLESS_EXCLUDED {
            if !run.excluded.contains(&tool) {
                run.excluded.push(tool);
            }
        }
    }
    run.headless_modes = plan.as_ref().is_some_and(|r| r.headless);
    let name = task.as_ref().and_then(|p| p["agent"].as_str()).or(agent_def.as_ref().map(|d| d.name.as_str()));
    let name = name.map(String::from);
    let mode = Mode::of(cli, plan, task, agent, resume.is_some());
    owner::set_run_info(mode.run_kind(), name.as_deref());
    owner::set_run_build(env!("MU_VERSION"), mu_base::wire::WIRE, mu_base::wire::MIN_WIRE);

    let cfgs_ui = cfgs.clone();
    let (providers_ui, ctx_ui, cwd_ui) = (providers.clone(), ctx.clone(), cwd.clone());
    let agent_mode = mode.agent_mode();
    let rt = mu_base::runtime::current_thread_runtime()?;
    let local = tokio::task::LocalSet::new();
    let outcome = local.block_on(&rt, async move {
        let armed = match mode.arm() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("mu: cannot install the SIGUSR1 handler: {e}");
                return RunOutcome::Exit(1);
            }
        };
        let mut handle = build_agent(
            AgentSetup {
                providers,
                plugins: host.clone(),
                ctx: ctx.clone(),
                model: spec,
                thinking,
                deliver: deliver::detached_starter(),
                run,
                output_schema: output_schema.clone(),
            },
            cwd,
            agent_mode,
        );
        if let Some(p) = resume {
            let _ = handle.cmd.send(events::Command::Resume(p));
        }
        // The limit must follow model selection and any resume.
        if let Some(max) =
            context_limit.filter(|_| deferred_model.is_none() && !matches!(armed, Armed::Tui { pick_session: true }))
        {
            let _ = handle.cmd.send(events::Command::SetContextLimit(max));
        }
        // Same order as above: the handler first, then the record flag, then the agent task.
        if let Some(wake) = handle.wake.take() {
            match inbox::forward_signal(wake) {
                Ok(()) => owner::set_inbox(),
                Err(e) => {
                    eprintln!("mu: cannot install the SIGUSR2 handler ({e}); `mu notify` messages will only queue")
                }
            }
        }
        let agent_task = handle.task;
        let serving = matches!(armed, Armed::Agent { .. });
        let (outcome, printer) = match armed {
            Armed::Tui { pick_session } => {
                signals::cancel_turn_on_sigusr1(handle.cmd.clone());
                let ui = Ui {
                    cfgs: cfgs_ui,
                    providers: providers_ui,
                    ctx: ctx_ui,
                    cwd: cwd_ui,
                    pick_session,
                    view,
                    permissions,
                    context_limit,
                };
                let (ui_tx, ui_ev) = tokio::sync::mpsc::unbounded_channel();
                // The terminal's presence pulses are the server's to count; everything else reaches the agent.
                let (terminal_cmd, terminal_rx) = tokio::sync::mpsc::unbounded_channel();
                let (presence_tx, presence_rx) = tokio::sync::mpsc::unbounded_channel();
                tokio::task::spawn_local(serve::split_presence(terminal_rx, handle.cmd.clone(), presence_tx));
                let (cmd, ev) = if mu_base::wire::loopback_on() {
                    mu_base::wire::loopback(terminal_cmd, ui_ev)
                } else {
                    (terminal_cmd, ui_ev)
                };
                let agent_cmd = handle.cmd.clone();
                let outcome = tui(&host, ui, cmd, ev, notice_rx, (handle.cmd, handle.ev, ui_tx, presence_rx)).await;
                // The UI can end without asking the agent to: the terminal closed, or it never opened.
                let _ = agent_cmd.send(events::Command::Cancel);
                let _ = agent_cmd.send(events::Command::Exit);
                (outcome, None)
            }
            Armed::Agent { resumed } => {
                signals::cancel_turn_on_sigusr1(handle.cmd.clone());
                host.set_interactive();
                let providers_serve = providers_ui.clone();
                let local = mu_tui::host::local::LocalHost::new(providers_ui, ctx_ui, host.clone(), cwd_ui)
                    .with_permissions_flag(permissions);
                let init = serve::Init {
                    deferred_context_limit: context_limit.filter(|_| deferred_model.is_some()),
                    host: Rc::new(local),
                    providers: Some(providers_serve),
                    cmd: handle.cmd,
                    ev: handle.ev,
                    notices: notice_rx,
                    resumed,
                    config: cfgs_ui.mu.agent.clone(),
                    notify: cfgs_ui.mu.notify,
                    deferred_model,
                };
                (RunOutcome::Exit(serve::run(init).await), None)
            }
            Armed::Subagent { task } => {
                let printer = spawn_notice_printer(notice_rx);
                plugin::process::exit_on_signals();
                let model = headless::SubagentModel { id: initial_model, selector: role_sel.as_deref() };
                let code = subagent(&task, model, output_schema, handle.cmd, handle.ev, lines).await;
                (RunOutcome::Exit(code), Some(printer))
            }
            Armed::Print { run, stop } => {
                let printer = spawn_notice_printer(notice_rx);
                plugin::process::exit_on_signals();
                host.warnings.iter().for_each(|w| eprintln!("warning: {w}"));
                let code = print(run, stop, handle.cmd, handle.ev).await;
                (RunOutcome::Exit(code), Some(printer))
            }
        };
        let outcome = match agent_task.await {
            Err(e) => {
                eprintln!("mu: agent task failed: {e}");
                if let RunOutcome::Move(request) = outcome {
                    eprintln!("Move not started. Resume with {}", request.resume_hint(paths::profile().as_deref()));
                }
                RunOutcome::Exit(1)
            }
            Ok(()) => outcome,
        };
        host.shutdown_all().await;
        if serving {
            state::shutdown();
        }
        // Notices raised during shutdown are printed before the process exits.
        if let Some((done, handle)) = printer {
            let _ = done.send(());
            let _ = handle.await;
        }
        outcome
    });
    drop(local);
    drop(rt);
    finish_tui(outcome)
}

/// The TUI must have restored the terminal and the source runtime must have shut down.
fn finish_tui(outcome: RunOutcome) -> Result<i32> {
    match outcome {
        RunOutcome::Exit(code) => Ok(code),
        RunOutcome::Move(request) => move_and_attach(request),
    }
}

fn move_and_attach(request: MoveRequest) -> Result<i32> {
    use anyhow::Context as _;
    let hint = request.resume_hint(paths::profile().as_deref());
    migration::run(request.source, request.id, request.destination, true, false).with_context(|| {
        format!(
            "move or attach failed; if the destination did not start and the source is not archived, resume with {hint}"
        )
    })
}

fn is_locked(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<mu_common::sealed::SealedError>(), Some(mu_common::sealed::SealedError::Locked))
}

/// The agent `--agent` names, from the project's or the user's agent files.
fn named_agent(cli: &Cli, ctx: &context::Context) -> Result<Option<context::AgentDef>> {
    let Some(name) = &cli.agent else { return Ok(None) };
    match ctx.agents.iter().find(|a| &a.name == name) {
        Some(d) => Ok(Some(d.clone())),
        None => bail!("unknown agent `{name}`; use .mu/agents or {}/agents", paths::profile_home().display()),
    }
}

/// The model selector: `--model`, else the subagent task's own `model` or its role, else the agent file's.
fn select_model(
    cli: &Cli,
    cfgs: &mu_base::config::Configs,
    agent_def: Option<&context::AgentDef>,
    task: Option<&Value>,
) -> Result<Option<String>> {
    if cli.model.is_some() {
        return Ok(cli.model.clone());
    }
    let Some(p) = task else { return Ok(agent_def.and_then(|d| agent_selector(d, cfgs))) };
    if let Some(m) = p["model"].as_str() {
        let role = m.trim_start_matches('@');
        return Ok(Some(
            models::role_selector(role, cfgs).ok_or_else(|| anyhow!(mu_base::roles::not_configured(role, cfgs)))?,
        ));
    }
    let role = if p["agent"] == context::SCOUT { context::SCOUT } else { context::TASK };
    Ok(match agent_def {
        Some(d) => agent_selector(d, cfgs),
        None => models::role_selector(role, cfgs),
    })
}

/// The session `--resume` or `--continue` names.
fn find_resume(cli: &Cli, cwd: &std::path::Path) -> Result<Option<std::path::PathBuf>> {
    Ok(match (&cli.resume, cli.continue_latest) {
        (Some(Some(p)), _) => match list::find(cwd, p) {
            Ok(f) => Some(f),
            Err(e) => bail!("{e}"),
        },
        (_, true) => match list::latest_for(cwd) {
            Some(p) => Some(p),
            None => bail!("no sessions for {} in {}", cwd.display(), paths::session_dir(cwd).display()),
        },
        _ => None,
    })
}

/// What a subagent run takes from its task: its tools, its parent and its request budget.
fn apply_task(run: &mut agent::RunConfig, p: &Value, cfgs: &mu_base::config::Configs) {
    run.subagent = true;
    run.excluded = agent::HEADLESS_EXCLUDED.to_vec();
    run.parent_session = p["parentSession"].as_str().map(std::path::PathBuf::from);
    run.inherited_permissions = p.get("permissions").cloned();
    // A budget the parent cannot raise: `[task] soft_request_budget`, capped per agent.
    let agent_name = p["agent"].as_str().unwrap_or(context::TASK);
    let cfg = mu_tools::tools::task::soft_request_budget(agent_name, cfgs.mu.task.soft_request_budget);
    run.request_budget = match p["requestBudget"].as_u64().filter(|n| *n > 0).map(|n| n as u32) {
        Some(n) if cfg > 0 => cfg.min(n),
        Some(n) => n,
        None => cfg,
    };
    run.cost_cap = p["maxCost"].as_f64().unwrap_or(0.0);
    run.budget_notice = cfgs.mu.task.budget_notice;
    run.prompt_cache_fanout = cfgs.mu.task.prompt_cache_fanout;
    run.parent_arm = p["toolArm"].as_str().map(mu_base::config::ToolArm::parse);
}

/// The MCP servers a run may use: what its parent may (the payload's `mcpServers`), narrowed by its
/// agent's `[task.agent_mcp]` entry or else the agent file's `mcp:`.
fn mcp_scope(
    cfgs: &mu_base::config::Configs,
    def: Option<&context::AgentDef>,
    task: Option<&Value>,
) -> Option<Vec<String>> {
    use mu_base::mcp::{narrow_scope, server_scope};
    let inherited = task.and_then(|p| p.get("mcpServers")).and_then(server_scope);
    let name = def.map(|d| d.name.as_str()).or(task.map(|p| p["agent"].as_str().unwrap_or(context::TASK)));
    let declared = match name.and_then(|n| cfgs.mu.task.agent_mcp.get(n)) {
        Some(v) => server_scope(v),
        None => def.and_then(|d| d.mcp.clone()),
    };
    narrow_scope(inherited, declared)
}

/// The one thread that reads stdin; the receiver gets each line the parent sends after the task.
fn spawn_reader() -> UnboundedReceiver<String> {
    use std::io::BufRead;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(std::result::Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn require_output_schema(run: &mut agent::RunConfig, s: &Value) -> Result<()> {
    if let Err(e) = schema::check_schema(s) {
        bail!("bad subagent input: {e}");
    }
    let note = "\nThis task has an output schema. Finish by calling the `yield` tool with `data` matching it; a plain final message is not a result.\n";
    run.agent_prompt = Some(run.agent_prompt.take().unwrap_or_default() + note);
    Ok(())
}

/// What the TUI needs besides the agent's channels.
struct Ui {
    cfgs: Rc<mu_base::config::Configs>,
    providers: Rc<mu_provider::provider::client::Providers>,
    ctx: Rc<context::Context>,
    cwd: std::path::PathBuf,
    pick_session: bool,
    view: Option<std::path::PathBuf>,
    permissions: Option<PermissionMode>,
    context_limit: Option<bool>,
}

/// The interactive TUI until the user quits.
async fn tui(
    host: &Rc<plugin::host::PluginHost>,
    ui: Ui,
    cmd_tx: UnboundedSender<events::Command>,
    ev_rx: UnboundedReceiver<events::AgentEvent>,
    notice_rx: UnboundedReceiver<String>,
    observers: (
        UnboundedSender<events::Command>,
        UnboundedReceiver<events::AgentEvent>,
        UnboundedSender<events::AgentEvent>,
        UnboundedReceiver<bool>,
    ),
) -> RunOutcome {
    host.set_interactive();
    let local = mu_tui::host::local::LocalHost::new(ui.providers.clone(), ui.ctx.clone(), host.clone(), ui.cwd.clone())
        .with_session_sources(ui.cfgs.mu.session_sources())
        .with_permissions_flag(ui.permissions);
    // Loopback: every host call answers later, as a remote host's do.
    let host_for_ui: Rc<dyn mu_tui::host::Host> =
        if mu_base::wire::loopback_on() { Rc::new(mu_tui::host::Deferred(local)) } else { Rc::new(local) };
    let schedule = mu_tui::host::schedule::Schedule::default();
    tokio::task::spawn_local(serve::observe(serve::Hosted {
        host: host_for_ui.clone(),
        schedule: schedule.clone(),
        cmd: observers.0,
        events: observers.1,
        ui: observers.2,
        presence: observers.3,
    }));
    mu_tui::app::run(mu_tui::app::AppInit {
        host: host_for_ui,
        schedule,
        move_source: Some("local".into()),
        cmd_tx,
        ev_rx,
        notice_rx,
        cwd: ui.cwd,
        pick_session: ui.pick_session,
        pick_context_limit: ui.context_limit.filter(|_| ui.pick_session),
        view: ui.view,
        theme: ui.cfgs.mu.theme.clone(),
        keys: ui.cfgs.mu.keys.clone(),
        notify: ui.cfgs.omp.completion.notify,
        switches: ui.cfgs.mu.notify,
        hide_thinking: ui.cfgs.hide_thinking_block(),
        smooth_streaming: ui.cfgs.smooth_streaming(),
        display: ui.cfgs.mu.display,
        status_levels: ui.cfgs.mu.status,
        hyperlinks: ui.cfgs.mu.display.hyperlinks,
        github: ui.cfgs.mu.github.enabled,
    })
    .await
}

/// `-p` and `mu plan`: the first command runs to the end of its turn, the answer on stdout.
async fn print(
    run: PrintRun,
    stop: UnboundedReceiver<()>,
    cmd: UnboundedSender<events::Command>,
    ev: UnboundedReceiver<events::AgentEvent>,
) -> i32 {
    headless::print_mode(run.first, run.expect_park, cmd, ev, run.max_cost, run.schema, stop).await
}

/// `--headless`: the task's prompt runs as a subagent.
async fn subagent(
    p: &Value,
    model: headless::SubagentModel<'_>,
    output_schema: Option<Value>,
    cmd: UnboundedSender<events::Command>,
    ev: UnboundedReceiver<events::AgentEvent>,
    lines: UnboundedReceiver<String>,
) -> i32 {
    let extra = p["context"].as_str().filter(|c| !c.is_empty());
    let task = p["task"].as_str().unwrap_or("");
    let prompt = extra.map_or(task.to_string(), |c| format!("{c}\n\n{task}"));
    headless::subagent_mode(prompt, output_schema, model, cmd, ev, lines).await
}

/// The subagent task on stdin, and the agent it names: a project agent, else one of mu's built-in
/// `task` and `scout`, whose tool allowlist and instructions then come from that definition.
fn read_task(ctx: &context::Context) -> Result<(Value, Option<context::AgentDef>)> {
    use std::io::BufRead;
    let mut stdin = std::io::stdin().lock();
    mu_common::sealed::unlock_subagent(&paths::profile_home(), &mut stdin)?;
    // Only the first line: later lines are the parent's approval answers, read as they arrive.
    let mut input = String::new();
    stdin.read_line(&mut input)?;
    task_line(ctx, &input)
}

/// The first line as a payload and the agent it names; a payload without `agent` runs the worker.
fn task_line(ctx: &context::Context, input: &str) -> Result<(Value, Option<context::AgentDef>)> {
    let p: Value = serde_json::from_str(input).map_err(|e| anyhow::anyhow!("bad subagent input: {e}"))?;
    let mut def = None;
    if let Some(name) = p["agent"].as_str() {
        match ctx.agents.iter().find(|a| a.name == name).cloned().or_else(|| context::builtin_agent(name)) {
            Some(d) => def = Some(d),
            None => bail!("unknown agent `{name}`"),
        }
    }
    Ok((p, def))
}

fn apply_agent(run: &mut agent::RunConfig, def: &context::AgentDef) {
    run.allow = def.tools.clone();
    run.excluded = agent::HEADLESS_EXCLUDED.to_vec();
    run.agent_prompt = Some(format!(
        "\nYou are running as the agent `{0}`. Follow its instructions exactly; they override your defaults.\n<agent name=\"{0}\">\n{1}\n</agent>\n",
        def.name,
        def.prompt.trim()
    ));
}

/// The result schema of a `--headless` run: the caller's `outputSchema`, else the agent file's `output:` (as omp).
fn task_output_schema(payload: &Value, def: Option<&context::AgentDef>) -> Option<Value> {
    payload.get("outputSchema").filter(|s| !s.is_null()).cloned().or_else(|| def.and_then(|d| d.output.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_task_can_lower_its_budget_and_cap_its_cost() {
        let run = |p: Value, configured: u32| {
            let mut cfgs = mu_base::config::Configs::default();
            cfgs.mu.task.soft_request_budget = configured;
            let mut run = agent::RunConfig::default();
            apply_task(&mut run, &p, &cfgs);
            (run.request_budget, run.cost_cap)
        };
        assert_eq!(run(json!({"agent": "task"}), 200), (200, 0.0), "nothing asked, the configured budget");
        assert_eq!(run(json!({"agent": "task", "requestBudget": 10}), 200), (10, 0.0), "lowered");
        assert_eq!(run(json!({"agent": "task", "requestBudget": 500}), 200), (200, 0.0), "never raised");
        assert_eq!(run(json!({"agent": "task", "requestBudget": 10}), 0), (10, 0.0), "a budget where none is set");
        assert_eq!(run(json!({"agent": "task", "maxCost": 0.5}), 200), (200, 0.5));
    }

    #[test]
    fn a_task_runs_in_the_tool_arm_its_parent_sends() {
        use mu_base::config::ToolArm;
        let arm = |p: Value| {
            let mut run = agent::RunConfig::default();
            apply_task(&mut run, &p, &mu_base::config::Configs::default());
            run.parent_arm
        };
        assert_eq!(arm(json!({"agent": "scout", "toolArm": "shell"})), Some(Some(ToolArm::Shell)));
        assert_eq!(arm(json!({"agent": "scout", "toolArm": "control"})), Some(Some(ToolArm::Control)));
        assert_eq!(arm(json!({"agent": "scout", "toolArm": "off"})), Some(None), "kept out of the test");
        assert_eq!(arm(json!({"agent": "scout"})), None, "an older parent: the config decides");
    }

    #[test]
    fn task_output_schema_prefers_caller_then_agent() {
        let def = context::AgentDef {
            name: "x".into(),
            description: "d".into(),
            tools: None,
            model: vec![],
            thinking: None,
            mcp: None,
            prompt: String::new(),
            output: Some(json!({"type":"object"})),
        };
        assert_eq!(
            task_output_schema(&json!({"outputSchema":{"type":"string"}}), Some(&def)),
            Some(json!({"type":"string"}))
        );
        assert_eq!(task_output_schema(&json!({"outputSchema":null}), Some(&def)), Some(json!({"type":"object"})));
        assert_eq!(task_output_schema(&json!({}), None), None);
    }

    /// A `scout` payload carries no agent file, so the built-in one has to supply both the
    /// instructions and the read-only allowlist; the worker gets every tool the run offers.
    #[test]
    fn a_scout_payload_gets_the_builtin_scout() {
        let ctx = context::Context::default();
        let (_, def) = task_line(&ctx, "{\"task\":\"t\",\"agent\":\"scout\"}\n").unwrap();
        let scout = def.expect("a scout");
        assert_eq!(scout.name, context::SCOUT);
        assert_eq!(
            scout.tools.as_deref(),
            Some(&["read".to_string(), "grep".into(), "glob".into(), "web_search".into(), "fetch".into()][..])
        );
        assert!(scout.prompt.contains("You are read-only"), "{}", scout.prompt);
        let (_, def) = task_line(&ctx, "{\"task\":\"t\",\"agent\":\"task\"}\n").unwrap();
        assert!(def.expect("a worker").tools.is_none(), "a worker gets every tool the run offers");
        let (_, def) = task_line(&ctx, "{\"task\":\"t\"}\n").unwrap();
        assert!(def.is_none(), "no agent in the payload means the default worker");
        assert!(task_line(&ctx, "{\"task\":\"t\",\"agent\":\"nope\"}\n").is_err());
    }
}
