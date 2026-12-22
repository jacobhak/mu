//! `mu remote`: agents on other machines, reached over the user's own ssh. Each `[remote.NAME]` in the active
//! profile's `config.toml` names an ssh host; listing it is what trusts it. Everything runs as
//! `ssh HOST mu ...` (`MU_SSH_PROGRAM` replaces `ssh`), the streams as `mu attach --stdio ID` and `mu host --stdio`.

mod client;
mod config;
mod connect;
mod fleet;
mod helper;
mod host;
mod manage;
mod rows;
mod ssh;

use anyhow::Result;
use clap::Subcommand;
use host::{UpdateOpts, Which};
use std::path::PathBuf;

#[derive(Subcommand)]
pub(crate) enum RemoteCommand {
    /// Open an agent on remote NAME in this terminal: join the one running, or start one.
    Open {
        name: String,
        /// Join the agent that has this session (id), or start one that resumes it.
        #[arg(long, value_name = "ID", conflicts_with = "continue_latest")]
        resume: Option<PathBuf>,
        /// Join the latest agent, or start one that continues the latest session.
        #[arg(short = 'c', long = "continue")]
        continue_latest: bool,
        /// The model a newly started agent uses.
        #[arg(long)]
        model: Option<String>,
    },
    /// Start an agent on remote NAME and print a session-source row for it (what mu's `/remote new` runs).
    New {
        name: String,
        /// The model the new agent uses.
        #[arg(long)]
        model: Option<String>,
        /// The folder on the remote the agent runs in.
        #[arg(long)]
        dir: Option<String>,
        /// Resume the session with this id (or return the live agent already holding it).
        #[arg(long, value_name = "ID")]
        resume: Option<String>,
    },
    /// The stream to agent ID on remote NAME, for `mu --attach`: `mu attach --stdio ID` over ssh. Plain lines on
    /// stdin and stdout.
    Connect { name: String, id: String },
    /// The profile's host stream on remote NAME: `mu host --stdio` over ssh. Plain lines on stdin and stdout.
    Host { name: String },
    /// What `MU_ATTACH_HELPER` runs: `forward`, `unforward`, `read` and `write` for agent ID on remote NAME.
    #[command(hide = true)]
    Helper {
        name: String,
        id: String,
        verb: String,
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        args: Vec<String>,
    },
    /// The configured remotes and whether each answers.
    List,
    /// Check that remote NAME is reachable, runs `mu` and lists its agents.
    Check { name: String },
    /// A `[sessions] sources` command: the agents on every remote (or NAME), as JSON lines.
    Rows {
        name: Option<String>,
        /// Stream changes until stdin closes (`refresh` on stdin lists again), as with `MU_SOURCES_WATCH=1`.
        #[arg(long)]
        watch: bool,
    },
    /// List the agents on every remote, or on NAME.
    Agents {
        name: Option<String>,
        /// One JSON object per line.
        #[arg(long)]
        json: bool,
    },
    /// Which `mu` this machine and each remote (or NAME) runs: version, wire range, newer release, omp/pi against
    /// their pins, gateway, and how many agents run an older build. Asks each remote, so it can take a while.
    Status {
        name: Option<String>,
        /// One JSON object per line (`remote` is null for this machine).
        #[arg(long)]
        json: bool,
    },
    /// Update `mu` on every remote, or on NAME (`mu update` there), then restart the agents that run the old
    /// build: an idle agent at once, a busy one when its turn ends, one that waits for an answer stays paused.
    Update {
        name: Option<String>,
        /// Every remote (the default without NAME).
        #[arg(long, conflicts_with = "name")]
        all: bool,
        /// Install this release tag instead of the latest.
        #[arg(long)]
        tag: Option<String>,
        /// Replace a dev build.
        #[arg(long)]
        force: bool,
        /// Leave the running agents on the old build.
        #[arg(long)]
        no_restart: bool,
        /// Only bring the remote's omp and pi (or the named one) to their pins; `mu` and the agents stay as they are.
        #[arg(long, value_name = "omp|pi", num_args = 0..=1, conflicts_with_all = ["tag", "force"])]
        upstream: Option<Option<String>>,
        /// Update only this configured runtime; leave agents running.
        #[arg(long, value_parser = ["claude", "codex", "antigravity"], conflicts_with_all = ["tag", "force", "upstream"], requires = "name")]
        runtime: Option<String>,
        /// Seconds a busy agent may take to end its turn before it is restarted.
        #[arg(long, value_name = "SECONDS")]
        wait: Option<u64>,
        /// One JSON object per remote.
        #[arg(long)]
        json: bool,
    },
    /// Restart agent ID, every agent (`--all`) or those on an older build (`--stale`) on remote NAME, keeping their
    /// sessions and clients.
    Restart {
        name: String,
        #[arg(required_unless_present_any = ["all", "stale"], conflicts_with_all = ["all", "stale"])]
        id: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        stale: bool,
        /// Seconds a busy agent may take to end its turn.
        #[arg(long, value_name = "SECONDS")]
        wait: Option<u64>,
        /// One JSON object per agent.
        #[arg(long)]
        json: bool,
    },
    /// End agent ID on remote NAME.
    Stop { name: String, id: String },
    /// Cancel the current turn of agent ID on remote NAME.
    Cancel { name: String, id: String },
    /// Leave a message for agent ID on remote NAME (`-` reads it from stdin).
    Notify {
        name: String,
        id: String,
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
}

/// Runs the command and returns the process exit code.
pub(crate) fn run(command: RemoteCommand) -> Result<i32> {
    match command {
        RemoteCommand::Open { name, resume, continue_latest, model } => {
            client::open(&name, resume, continue_latest, model)
        }
        RemoteCommand::New { name, model, dir, resume } => client::new_agent(&name, model, dir, resume),
        RemoteCommand::Connect { name, id } => connect::connect(&name, &id),
        RemoteCommand::Host { name } => connect::host(&name),
        RemoteCommand::Helper { name, id: _, verb, args } => helper::run(&name, &verb, &args),
        RemoteCommand::List => rows::list(),
        RemoteCommand::Check { name } => rows::check(&name),
        RemoteCommand::Rows { name, watch } => rows::rows(name.as_deref(), watch),
        RemoteCommand::Agents { name, json } => manage::agents(name.as_deref(), json),
        RemoteCommand::Status { name, json } => fleet::status(name.as_deref(), json),
        RemoteCommand::Update { name, all: _, tag, force, no_restart, upstream, runtime, wait, json } => {
            let opts = UpdateOpts { tag, force, upstream, runtime };
            let restart = !no_restart && opts.upstream.is_none() && opts.runtime.is_none();
            fleet::update(name.as_deref(), &opts, restart, wait, json)
        }
        RemoteCommand::Restart { name, id, all: _, stale, wait, json } => {
            let which = match id {
                Some(id) => Which::Id(id),
                None if stale => Which::Stale,
                None => Which::All,
            };
            fleet::restart(&name, which, wait, json)
        }
        RemoteCommand::Stop { name, id } => manage::stop(&name, &id),
        RemoteCommand::Cancel { name, id } => manage::cancel(&name, &id),
        RemoteCommand::Notify { name, id, text } => manage::notify(&name, &id, &text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: RemoteCommand,
    }

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(["remote"].into_iter().chain(args.iter().copied()))
    }

    #[test]
    fn open_takes_a_name_and_either_resume_or_continue() {
        assert!(parse(&["open", "devbox", "--resume", "ab", "--model", "p/m"]).is_ok());
        assert!(parse(&["open", "devbox", "-c"]).is_ok());
        assert!(parse(&["open", "devbox", "-c", "--resume", "ab"]).is_err());
        assert!(parse(&["open"]).is_err());
    }

    #[test]
    fn restart_needs_an_id_or_all_or_stale() {
        assert!(parse(&["restart", "devbox"]).is_err());
        assert!(parse(&["restart", "devbox", "abc"]).is_ok());
        assert!(parse(&["restart", "devbox", "--all"]).is_ok());
        assert!(parse(&["restart", "devbox", "--stale", "abc"]).is_err());
    }

    #[test]
    fn rows_takes_an_optional_name_and_watch() {
        assert!(parse(&["rows"]).is_ok() && parse(&["rows", "devbox", "--watch"]).is_ok());
    }

    #[test]
    fn update_distinguishes_release_runtime_and_upstream_targets() {
        assert!(parse(&["update", "--upstream", "omp"]).is_ok());
        assert!(parse(&["update", "--upstream", "--tag", "t"]).is_err());
        assert!(parse(&["update", "--runtime", "claude"]).is_err(), "a runtime needs a remote");
        assert!(parse(&["update", "devbox", "--runtime", "claude"]).is_ok());
        assert!(parse(&["update", "devbox", "--all"]).is_err());
    }
}
