//! The `mu` command line: the flags and subcommands. Model selection lives in `select`.

pub mod agents;
pub mod attach;
pub mod auth;
mod chatgpt_login;
pub mod dependencies;
pub mod docs;
pub mod doctor;
pub mod models;
pub mod predict;
pub mod providers;
pub mod push;
mod secret;
pub mod select;
pub mod session;
pub mod web;

use crate::workflow::{deliver, plans_cli};
use anyhow::{Result, bail};
use clap::Parser;
use std::path::PathBuf;

/// Passes when `--yes` was given or the user answered `y`/`yes` to the prompt.
pub(crate) fn approved(yes: bool, answer: Option<String>) -> Result<()> {
    if yes || answer.is_some_and(|a| matches!(a.trim().to_ascii_lowercase().as_str(), "y" | "yes")) {
        return Ok(());
    }
    bail!("approval needed: rerun with --yes after reading the text above")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum SchemaMode {
    #[default]
    Strict,
    Permissive,
}

/// The `--output-schema` value as a checked JSON Schema.
pub fn output_schema(value: &str) -> Result<serde_json::Value> {
    let value = value.trim();
    let text = if value.starts_with('{') {
        value.to_string()
    } else {
        std::fs::read_to_string(value).map_err(|e| anyhow::anyhow!("--output-schema: cannot read {value}: {e}"))?
    };
    let parsed = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("--output-schema: invalid JSON: {e}"))?;
    let schema = mu_base::jtd::output_schema(&parsed)
        .map_err(|e| anyhow::anyhow!("--output-schema: invalid output schema: {e}"))?;
    if schema.as_object().is_some_and(|s| s.is_empty()) {
        bail!("--output-schema: the schema does not constrain the result");
    }
    Ok(schema)
}

#[derive(Parser)]
#[command(name = "mu", version = env!("MU_VERSION"))]
pub struct Cli {
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(mu_base::models::Thinking::NAMES))]
    pub thinking: Option<String>,
    /// Tool permissions: `ask`, `edits` or `yolo` (default: the config's mode).
    #[arg(long, global = true, value_parser = clap::builder::PossibleValuesParser::new(mu_base::permissions::PermissionMode::NAMES))]
    pub permissions: Option<String>,
    /// Context limit of the session's model: `max` uses the largest window its provider advertises instead of
    /// the configured one and the compaction thresholds, `reset` goes back. Kept in the session for that model.
    #[arg(long, global = true, value_name = "max|reset", value_parser = ["max", "reset"])]
    pub context_limit: Option<String>,
    /// Resume the latest session for this directory.
    #[arg(short = 'c', long = "continue")]
    pub continue_latest: bool,
    /// Resume a session by id or path, or pick one when no value is given.
    #[arg(long, num_args = 0..=1)]
    pub resume: Option<Option<PathBuf>>,
    /// Config profile (sets MU_PROFILE; OMP_PROFILE and PI_PROFILE name one too).
    #[arg(long)]
    pub profile: Option<String>,
    /// Palette for this run, overriding `[theme] source` (a bundled name, `terminal`, or a file).
    #[arg(long)]
    pub theme: Option<String>,
    /// Run one prompt and print the final answer.
    #[arg(short = 'p', long = "print")]
    pub print: Option<String>,
    /// Run as a subagent: read one JSON task on stdin, write NDJSON results.
    #[arg(long, hide = true)]
    pub headless: bool,
    /// Run `-p` as a custom agent from `.mu/agents` or the profile's `agents` directory.
    #[arg(long, requires = "print")]
    pub agent: Option<String>,
    /// Abort `-p` once the session has cost more than this many USD.
    #[arg(long, requires = "print")]
    pub max_cost: Option<f64>,
    /// Disable all tools for `-p` except `yield` when `--output-schema` is set.
    #[arg(long, requires = "print", conflicts_with = "headless")]
    pub no_tools: bool,
    /// With `-p`: print only a result that matches this JSON Schema or JTD, given inline (starting with `{`)
    /// or as a file path. The model submits it with `yield`; a run without a valid result exits 4.
    #[arg(long, value_name = "JSON|PATH", requires = "print")]
    pub output_schema: Option<String>,
    /// How a result that still does not match after three rejections ends the run: `strict` (the default)
    /// exits 4, `permissive` prints it with a warning.
    #[arg(long, value_name = "MODE", value_enum, requires = "output_schema")]
    pub output_schema_mode: Option<SchemaMode>,
    /// Run the UI as a client of the `mu agent` that this shell command's stdin and stdout reach, for example
    /// `ssh host mu attach --stdio ID`. The command is run again when it drops. See docs/remote.md.
    #[arg(
        long,
        value_name = "COMMAND",
        conflicts_with_all = ["resume", "continue_latest", "print", "headless", "acp", "context_limit"]
    )]
    pub attach: Option<String>,
    /// With `--attach`: the SSH ed25519 private key that unlocks a sealed agent (default ~/.ssh/id_ed25519).
    #[arg(long, value_name = "PATH", requires = "attach")]
    pub state_key: Option<PathBuf>,
    /// Serve the Agent Client Protocol over stdio.
    #[arg(long, conflicts_with_all = ["resume", "continue_latest", "print", "headless"])]
    pub acp: bool,
    #[command(subcommand)]
    pub command: Option<Sub>,
}

#[derive(clap::Subcommand)]
pub enum Sub {
    /// Check for a newer release and install it (uses the public GitHub API; falls back to an authenticated gh for a private fork).
    Update {
        /// Only report whether a newer release exists, and whether installed omp/pi are at their pins.
        #[arg(long)]
        check: bool,
        /// With --check: print one JSON object (version, wire range, release status, upstream tools, gateway).
        #[arg(long, requires = "check")]
        json: bool,
        /// Replace a dev build.
        #[arg(long)]
        force: bool,
        /// Install this release tag instead of the latest.
        #[arg(long)]
        tag: Option<String>,
        /// Bring the installed omp and pi (or just the named one) to the pins this build embeds, leaving mu itself alone.
        #[arg(long, value_name = "omp|pi", num_args = 0..=1, conflicts_with_all = ["check", "force", "tag"])]
        upstream: Option<Option<String>>,
        /// Run the configured CLI's own updater, leaving mu alone.
        #[arg(long, value_parser = ["claude", "codex", "antigravity"], conflicts_with_all = ["check", "force", "tag", "upstream"])]
        runtime: Option<String>,
    },
    /// Provider API keys and the ChatGPT sign-in: `mu auth add|login|logout|list|rm|test`. A provider
    /// with a key or a sign-in is used directly, without omp.
    Auth {
        #[command(subcommand)]
        cmd: auth::Cmd,
    },
    /// Optional programs and data (omp, pi, Claude Code, Codex, Antigravity, prediction weights): `mu dependencies
    /// list|check|install|update|remove|activate`. Nothing is downloaded until you approve the facts it shows.
    Dependencies {
        #[command(subcommand)]
        cmd: Option<dependencies::Cmd>,
    },
    /// Where mu runs from, which gateway it uses, and what in the config does not work, with the fixes. Exit
    /// codes: 0 no errors, 1 something the config asks for does not work.
    Doctor {
        /// Print one JSON object: version, mu_home, profile, config, gateway, findings.
        #[arg(long)]
        json: bool,
    },
    /// Custom OpenAI-compatible endpoints (vLLM, Modal, ...): `mu providers list|add|models|rm`. Their models
    /// are selected as `<id>/<model id>`, without omp.
    Providers {
        #[command(subcommand)]
        cmd: providers::Cmd,
    },
    /// Configure mu’s search plugin: `mu web status|use|reset`. Does not affect native CLI search.
    Web {
        #[command(subcommand)]
        cmd: web::Cmd,
    },
    /// Model config: `mu models import` copies omp's or pi's model setup into mu's own files.
    Models {
        #[command(subcommand)]
        cmd: models::Cmd,
    },
    /// Ghost-text prediction. `mu predict setup smollm` downloads the opt-in SmolLM weights.
    Predict {
        #[command(subcommand)]
        cmd: predict::Cmd,
    },
    /// Review the changes against a base the way `/review` does, without the TUI. Exit codes: 0 pass
    /// or nothing to review, 1 fixes needed, 2 the review could not complete.
    Review {
        /// Git ref to diff against; `HEAD` (the default) reviews uncommitted changes.
        #[arg(long, default_value = "HEAD")]
        base: String,
        /// The approved plan the changes should match.
        #[arg(long)]
        plan: Option<PathBuf>,
        /// What the reviewer should look at hardest.
        #[arg(long)]
        focus: Option<String>,
        /// Write the output here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Print markdown instead of JSON.
        #[arg(long)]
        markdown: bool,
    },
    /// Print the system prompt a fresh session in this directory would send, or its tool prompts. Nothing is
    /// saved or sent to a model.
    RenderSystem(crate::run::render::RenderArgs),
    /// Run an agent without a terminal. It prints `{"session":ID,"socket":PATH}`. Multiple clients can
    /// share the session over that Unix socket (see docs/remote.md). The agent keeps running when they leave.
    /// `mu agent list` lists the agents running here.
    Agent {
        #[arg(long)]
        model: Option<String>,
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(mu_base::models::Thinking::NAMES))]
        thinking: Option<String>,
        /// Resume this session (id or path) instead of starting a new one.
        #[arg(long)]
        resume: Option<PathBuf>,
        /// Resume the latest session for this directory.
        #[arg(short = 'c', long = "continue")]
        continue_latest: bool,
        /// Start the agent in the background: it leaves this terminal and session, logs to
        /// `<profile home>/logs/agent-<id>.log`, and this command prints `{"id":ID}` once it listens.
        #[arg(long, conflicts_with = "detached")]
        detach: bool,
        /// Return the resolved directory too, or reuse the live holder of a resumed session.
        #[arg(long, requires = "detach")]
        mobile: bool,
        /// What `--detach` starts: an agent that ignores SIGHUP and has its output in a log.
        #[arg(long, hide = true)]
        detached: bool,
        /// Who started this agent, for its owner record (`gui:<pid>`): a client that died before it
        /// recorded the agent finds it again by this name.
        #[arg(long)]
        owner: Option<String>,
        #[command(subcommand)]
        cmd: Option<AgentCmd>,
    },
    /// Start, join and manage agents on trusted SSH hosts.
    Remote {
        #[command(subcommand)]
        cmd: crate::remote::RemoteCommand,
    },
    /// The sessions of this profile: list and open them, archive and unarchive them.
    Session {
        #[command(subcommand)]
        cmd: session::Cmd,
    },
    /// Join a running `mu agent` from this process's stdin and stdout: copies lines to and from its socket.
    /// With no session it finds the one agent running in this directory.
    Attach {
        /// Required: the raw protocol stream, for `ssh host mu attach --stdio ID`.
        #[arg(long, required = true)]
        stdio: bool,
        /// Session id (prefix).
        session: Option<String>,
        /// A socket path, instead of a session.
        #[arg(long, conflicts_with = "session")]
        socket: Option<PathBuf>,
    },
    /// One-shot push broker call for an SSH client: reads one JSON line on stdin (`{"op":"enroll"|"refresh"|"remove"|"resolve",...}`)
    /// and prints the broker's one-line JSON response. Exit codes: 0 success, 1 error.
    Push,
    /// Print the version of each contract that programs reaching other machines use (docs/remote-contracts.md), as one JSON line.
    Contracts,
    /// Transfer a closed session and its Git workspace to a trusted named remote or local.
    Move {
        /// Full session id.
        id: String,
        destination: String,
        #[arg(long, default_value = "local")]
        from: String,
        /// Attach to the moved session in this terminal.
        #[arg(long, conflicts_with = "json")]
        attach: bool,
        /// Print the destination agent as a session row.
        #[arg(long)]
        json: bool,
    },
    /// A host process: answers a front end's host calls (models, keys, sign-ins, MCP, sessions, files) with no
    /// session behind it, over the lines of an agent's socket on stdin and stdout. The desktop app starts one per
    /// host; it ends when the connection does.
    Host {
        /// Required: the protocol on stdin and stdout, as `mu attach --stdio`.
        #[arg(long, required = true)]
        stdio: bool,
        /// Also run this machine's `[sessions] sources` for the `live_sessions`, `new_agent`, `remote_action` and
        /// `remote_maintain` calls, so a client that reaches this machine over SSH can use it as a gateway.
        #[arg(long)]
        sources: bool,
    },
    /// Take over a running `mu -p` session: stop it after its current step, then resume it here.
    Take {
        /// Session file or id (prefix).
        session: PathBuf,
    },
    /// Durable plans: park a plan, then refine and approve it later (see `mu plan --help`).
    Plan {
        #[command(subcommand)]
        cmd: plans_cli::PlanCmd,
    },
    /// Leave a message for a session; an interactive mu with it open wakes up and reads it.
    Notify {
        /// Session file or id (prefix).
        session: PathBuf,
        /// Who the message is from (shown to the model).
        #[arg(long)]
        from: Option<String>,
        /// The message; `-` reads it from stdin.
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
    /// Deliver a parked plan: approve and implement it, review it against the plan, send blocking findings back to the implementer (at most --max-fix rounds), then have it commit. Exit codes: 0 pass, 1 fixes still needed, 2 error or failed.
    Deliver(deliver::DeliverArgs),
    /// Move sessions, plans, prompt history and other state that older mu kept in $MU_HOME for every
    /// profile into $MU_HOME/profiles/<NAME>, where that omp profile now finds it. Run it once, with
    /// no mu open, for the profile you used. Exit codes: 0 done, 1 something was left in place, 2 bad name.
    MigrateProfile {
        name: String,
        /// Print what would move without changing anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum AgentCmd {
    /// List the agents running here, one per line.
    List {
        /// One JSON object per line: id, cwd, started (unix seconds), title, client, waiting.
        #[arg(long)]
        json: bool,
        /// One object for the phone app: agents, attachable terminal sessions, and whether sources are configured.
        #[arg(long, requires = "json")]
        mobile: bool,
        /// Only the fields used by the open workspace's agent switcher.
        #[arg(long, requires = "mobile")]
        watch_states: bool,
        /// Stream an initial JSON snapshot and changes. Send `refresh` on stdin to reconcile; EOF exits.
        #[arg(long, requires = "json", conflicts_with = "mobile")]
        watch: bool,
        /// Stream only the agent fields `mu remote rows` uses.
        #[arg(long, requires = "watch")]
        remote: bool,
    },
    /// End a running agent here: it ends its jobs and plugins and exits, as `/quit` does. ID is a session id or a prefix of one.
    Stop { id: String },
    /// Cancel the current turn of a running agent here; the agent keeps running.
    Cancel { id: String },
    /// Replace running agents with ones started from the installed `mu`, keeping their sessions and clients
    /// (which reconnect). An idle agent restarts at once; a busy one when its turn ends (up to --wait); one
    /// that waits for an answer is left alone. Exit codes: 0 nothing failed, 1 something failed.
    Restart {
        /// Session id (prefix) of one agent.
        #[arg(required_unless_present_any = ["all", "stale"], conflicts_with_all = ["all", "stale"])]
        id: Option<String>,
        /// Every agent running here.
        #[arg(long)]
        all: bool,
        /// Only agents that run another build than this `mu`.
        #[arg(long)]
        stale: bool,
        /// One JSON object per agent: id, status (`restarted`, `skipped_waiting` or `failed`), reason.
        #[arg(long)]
        json: bool,
        /// Seconds to wait for a busy agent's turn to end.
        #[arg(long, default_value_t = 600)]
        wait: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_takes_no_session_or_print_flags() {
        assert!(Cli::try_parse_from(["mu", "--acp", "-c"]).is_err());
        assert!(Cli::try_parse_from(["mu", "--acp", "--resume", "abc"]).is_err());
        assert!(Cli::try_parse_from(["mu", "--acp", "-p", "x"]).is_err());
        assert!(Cli::try_parse_from(["mu", "--acp", "--model", "a/b"]).is_ok());
    }

    #[test]
    fn attach_takes_a_command_and_an_optional_state_key() {
        let c = Cli::try_parse_from(["mu", "--attach", "ssh h mu attach --stdio x", "--state-key", "/k"]).unwrap();
        assert_eq!(
            (c.attach.as_deref(), c.state_key.as_deref()),
            (Some("ssh h mu attach --stdio x"), Some("/k".as_ref()))
        );
        assert!(Cli::try_parse_from(["mu", "--state-key", "/k"]).is_err(), "a key needs --attach");
        assert!(Cli::try_parse_from(["mu", "--attach", "x", "-c"]).is_err());
        assert!(Cli::try_parse_from(["mu", "--attach", "x", "-p", "hi"]).is_err());
    }

    #[test]
    fn context_limit_is_max_or_reset_for_any_run_that_owns_its_session() {
        let parse = |args: &[&str]| Cli::try_parse_from(["mu"].iter().chain(args));
        for args in [
            &["--context-limit", "max"][..],
            &["-p", "hi", "--context-limit", "reset"],
            &["--headless", "--context-limit", "max"],
            &["--resume", "abc", "--context-limit", "max"],
            &["--acp", "--context-limit", "max"],
            &["agent", "--context-limit", "max"],
            &["session", "open", "abc", "--context-limit", "max"],
        ] {
            assert!(parse(args).is_ok_and(|c| c.context_limit.is_some()), "{args:?}");
        }
        assert!(parse(&["--context-limit", "200000"]).is_err());
        assert!(parse(&["--context-limit"]).is_err());
        assert!(parse(&["--attach", "x", "--context-limit", "max"]).is_err());
    }

    #[test]
    fn agent_and_attach_take_their_own_flags() {
        assert!(Cli::try_parse_from(["mu", "agent", "--model", "a/b", "--resume", "abc"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "-c", "--permissions", "yolo"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "attach"]).is_err(), "the raw pipe needs --stdio");
        assert!(Cli::try_parse_from(["mu", "attach", "--stdio"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "attach", "--stdio", "abc"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "attach", "--stdio", "abc", "--socket", "/x"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "--detach"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json", "--watch"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json", "--watch", "--remote"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json", "--remote"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--watch"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json", "--mobile", "--watch"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json", "--mobile"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--mobile"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "list", "--json", "--watch-states"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "--mobile"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "stop", "abc"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "cancel", "abc"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "stop"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "restart", "abc"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "restart", "--all", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "restart", "--all", "--stale"]).is_ok());
        assert!(Cli::try_parse_from(["mu", "agent", "restart"]).is_err());
        assert!(Cli::try_parse_from(["mu", "agent", "restart", "abc", "--all"]).is_err());
    }

    #[test]
    fn session_flags_that_contradict_each_other_are_refused() {
        let parses = |args: &[&str]| Cli::try_parse_from(["mu", "session"].iter().chain(args)).is_ok();
        assert!(parses(&["list", "--archived", "--json", "word"]));
        assert!(!parses(&["list", "--archived", "--all"]));
        assert!(parses(&["open", "abc"]));
        assert!(parses(&["archive", "abc", "--when-finished"]));
        assert!(parses(&["archive", "abc", "--cancel"]));
        assert!(!parses(&["archive", "abc", "--when-finished", "--cancel"]));
        assert!(!parses(&["unarchive"]));
    }

    #[test]
    fn a_host_process_serves_sources_only_when_asked() {
        let sources = |args: &[&str]| match Cli::try_parse_from(["mu", "host"].into_iter().chain(args.iter().copied()))
            .map(|c| c.command)
        {
            Ok(Some(Sub::Host { stdio, sources })) => Some((stdio, sources)),
            _ => None,
        };
        assert_eq!(sources(&["--stdio"]), Some((true, false)));
        assert_eq!(sources(&["--stdio", "--sources"]), Some((true, true)));
        assert_eq!(sources(&["--sources"]), None, "the host protocol needs --stdio");
    }
}
