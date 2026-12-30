mod cli;
mod push;
mod remote;
mod run;
mod update;
mod workflow;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Sub};
use mu_base::secrets;
use workflow::{deliver, notify, plans_cli, review_cli, take};

fn main() {
    match dispatch() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("{e:#}");
            std::process::exit(1);
        }
    }
}

fn dispatch() -> Result<i32> {
    // Before any thread starts: every thread inherits the mask, and a blocked SIGTERM cannot be handled.
    let _ = mu_base::process::clear_signal_mask();
    mu_common::paths::check_home().map_err(anyhow::Error::msg)?;
    mu_provider::net::install_crypto();
    secrets::set_stored_refresh(mu_provider::auth::store::sync_redaction).map_err(anyhow::Error::msg)?;
    cli::docs::register()?;
    let mut cli = Cli::parse();
    if cli.no_tools && cli.command.is_some() {
        anyhow::bail!("--no-tools is only available with mu -p");
    }
    if let Some(p) = &cli.profile {
        // Single-threaded here: no runtime or plugin has started yet.
        unsafe { std::env::set_var("MU_PROFILE", p) };
    }
    if let Some(t) = &cli.theme {
        unsafe { std::env::set_var("MU_THEME", t) };
    }
    if matches!(
        cli.command,
        None | Some(Sub::Plan { .. })
            | Some(Sub::Agent { cmd: None, detach: false, .. })
            | Some(Sub::Session { cmd: cli::session::Cmd::Open { .. } })
    ) {
        std::thread::spawn(|| {
            mu_base::image::prune_blobs_now();
        });
    }
    match cli.command.take() {
        None => run::run(&cli, None),
        Some(Sub::Plan { cmd }) => match plans_cli::plan_run(cmd) {
            Ok(r) => run::run(&cli, Some(r)),
            Err(other) => Ok(plans_cli::run_cli(other, &std::env::current_dir()?)),
        },
        Some(Sub::Agent { cmd: Some(cli::AgentCmd::List { watch: true, remote, .. }), .. }) => {
            cli::agents::watch_list(remote)
        }
        Some(Sub::Agent { cmd: Some(cli::AgentCmd::List { json, mobile, watch_states, .. }), .. }) => {
            cli::agents::list(json, mobile, watch_states)
        }
        Some(Sub::Agent { cmd: Some(cli::AgentCmd::Stop { id }), .. }) => cli::agents::stop(&id),
        Some(Sub::Agent { cmd: Some(cli::AgentCmd::Cancel { id }), .. }) => cli::agents::cancel(&id),
        Some(Sub::Agent { cmd: Some(cli::AgentCmd::Restart { id, stale, json, wait, .. }), .. }) => {
            cli::agents::restart(id.as_deref(), stale, json, wait)
        }
        Some(Sub::Agent { detach: true, mobile, resume, .. }) => run::detach::run(mobile, resume.as_deref()),
        Some(Sub::Agent { model, thinking, resume, continue_latest, detached, owner, .. }) => {
            if detached {
                run::mark_detached();
            }
            if let Some(owner) = owner {
                mu_session::session::owner::set_run_owner(&owner);
            }
            cli.model = model.or(cli.model.take());
            cli.thinking = thinking.or(cli.thinking.take());
            cli.resume = resume.map(Some).or(cli.resume.take());
            cli.continue_latest |= continue_latest;
            run::run_agent(&cli)
        }
        Some(Sub::Session { cmd: cli::session::Cmd::Open { id } }) => {
            if cli.print.is_some() || cli.headless || cli.acp || cli.attach.is_some() {
                anyhow::bail!("mu session open takes no -p, --headless, --acp or --attach");
            }
            run::open(&cli, id.into())
        }
        Some(Sub::RenderSystem(args)) => run::render::run(&cli, args),
        Some(sub) => subcommand(sub, cli.context_limit.as_deref()),
    }
}

fn subcommand(sub: Sub, context_limit: Option<&str>) -> Result<i32> {
    match sub {
        Sub::Take { session } => take::run(&session, &std::env::current_dir()?, context_limit),
        Sub::Notify { session, from, text } => notify::run(&session, from.as_deref(), &text, &std::env::current_dir()?),
        Sub::Review { base, plan, focus, out, markdown } => {
            Ok(review_cli::run_cli(review_cli::CliOpts { base, plan, focus, out, markdown }, &std::env::current_dir()?))
        }
        Sub::Deliver(a) => Ok(deliver::run_cli(a, &std::env::current_dir()?)),
        Sub::Update { runtime: Some(name), .. } => update::runtimes::install(&name),
        Sub::Update { check, json, force, tag, upstream, .. } => update::run(check, force, tag, json, upstream),
        Sub::Auth { cmd } => cli::auth::run(cmd),
        Sub::Dependencies { cmd } => cli::dependencies::run(cmd),
        Sub::Doctor { json } => cli::doctor::run(json),
        Sub::Providers { cmd } => cli::providers::run(cmd),
        Sub::Web { cmd } => cli::web::run(cmd),
        Sub::Models { cmd } => cli::models::run(cmd),
        Sub::Predict { cmd } => cli::predict::run(cmd),
        Sub::MigrateProfile { name, dry_run } => workflow::migrate::run(&name, dry_run),
        Sub::Remote { cmd } => remote::run(cmd),
        Sub::Session { cmd } => session(cmd),
        Sub::Attach { session, socket, .. } => cli::attach::run(session.as_deref(), socket),
        Sub::Push => cli::push::run(),
        Sub::Contracts => {
            println!("{}", mu_base::contracts::json());
            Ok(0)
        }
        Sub::Host { sources, .. } => run::host::run(sources),
        Sub::Move { id, destination, from, attach, json } => run::migration::run(from, id, destination, attach, json),
        Sub::Plan { .. } => unreachable!("`mu plan` is routed in dispatch"),
        Sub::RenderSystem(_) => unreachable!("`mu render-system` is routed in dispatch"),
        Sub::Agent { .. } => unreachable!("`mu agent` is routed in dispatch"),
    }
}

fn session(cmd: cli::session::Cmd) -> Result<i32> {
    use cli::session::{Change, Cmd};
    use mu_base::lifecycle::Scope;
    match cmd {
        Cmd::List { query, archived, all, json } => {
            let scope = match (archived, all) {
                (true, _) => Scope::Archived,
                (_, true) => Scope::All,
                _ => Scope::Active,
            };
            cli::session::list(scope, query.unwrap_or_default(), json)
        }
        Cmd::Archive { id, when_finished, cancel } => {
            let change = match (when_finished, cancel) {
                (true, _) => Change::WhenFinished,
                (_, true) => Change::Cancel,
                _ => Change::Archive,
            };
            cli::session::change(&id, change)
        }
        Cmd::Unarchive { id } => cli::session::change(&id, Change::Unarchive),
        Cmd::Handoff { id, .. } => cli::session::handoff(&id),
        Cmd::Open { .. } => unreachable!("`mu session open` is routed in dispatch"),
    }
}
