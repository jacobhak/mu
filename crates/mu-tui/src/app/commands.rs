//! The built-in slash commands: the handler and argument completions of each, keyed by name. The names,
//! descriptions and flags are `mu_front::commands`. Help, completion and dispatch read both.

use super::slash::HOTKEYS;
use super::*;
use crate::widgets::complete::SubArgs;
use mu_base::config::Configs;
use mu_base::models::Thinking;
use mu_base::permissions::PermissionMode;
use mu_front::commands::{COMMANDS, CONTEXT_LIMITS, CONTEXT_SUBCOMMANDS, MCP_SUBCOMMANDS};
use mu_provider::auth::chatgpt::PROVIDER_ID;
use mu_provider::provider::providers;
use mu_tools::context::Context;

/// What the completion lists of the built-in commands are built from.
pub(super) struct CompleteCtx<'a> {
    pub ctx: &'a Context,
    pub cfg: &'a Configs,
    pub custom_ids: &'a [String],
}

/// The argument names and what each does (parallel; the second may be empty).
type Completions = fn(&CompleteCtx) -> (Vec<String>, Vec<String>);

pub(super) struct Handler {
    pub name: &'static str,
    pub complete: Option<Completions>,
    pub run: fn(&mut App, &str),
}

const fn cmd(name: &'static str, run: fn(&mut App, &str)) -> Handler {
    Handler { name, complete: None, run }
}

impl Handler {
    const fn complete(mut self, f: Completions) -> Self {
        self.complete = Some(f);
        self
    }
}

/// A built-in command's handler.
pub(super) struct Builtin {
    pub handler: &'static Handler,
}

fn names(items: impl IntoIterator<Item = String>) -> (Vec<String>, Vec<String>) {
    (items.into_iter().collect(), vec![])
}

fn complete_roles(c: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    crate::host::models::role_views(c.cfg, c.ctx).into_iter().map(|r| (format!("@{}", r.name), r.row())).unzip()
}

fn complete_modelset(c: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    let subs = [
        ("new", "Copy the active set into a new one and switch to it"),
        ("delete", "Remove a set"),
        ("rename", "Rename a set"),
        ("import", "Copy omp's model config"),
    ];
    let sets = c.cfg.set_names();
    let args = subs.iter().map(|s| s.0.to_string()).chain(sets.iter().cloned()).collect();
    let descs =
        subs.iter().map(|s| s.1.to_string()).chain(sets.iter().map(|_| "Switch to this set".to_string())).collect();
    (args, descs)
}

fn complete_login(c: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    names(
        [PROVIDER_ID.to_string(), "custom".to_string()]
            .into_iter()
            .chain(providers::api_key_defs().map(|d| d.id.to_string()))
            .chain(c.custom_ids.iter().cloned()),
    )
}

fn complete_logout(c: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    names(
        std::iter::once(PROVIDER_ID.to_string())
            .chain(providers::api_key_defs().map(|d| d.id.to_string()))
            .chain(c.custom_ids.iter().cloned()),
    )
}

fn strings(items: &[&str]) -> (Vec<String>, Vec<String>) {
    names(items.iter().map(|s| s.to_string()))
}

/// The verbs of `/agents` and `/remote` (`new` only for the latter), with what each does.
const AGENT_VERBS: [(&str, &str); 7] = [
    ("new", "Start an agent on a remote and attach to it"),
    ("stop", "End an agent"),
    ("cancel", "Cancel an agent's current turn"),
    ("notify", "Leave an agent a message"),
    ("attach", "Open an agent here"),
    ("update", "Update mu on a remote and restart its agents that run the old build"),
    ("status", "Show which mu a remote runs and how many of its agents are behind"),
];

fn complete_agents(_: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    AGENT_VERBS[1..5].iter().map(|&(a, d)| (a.to_string(), d.to_string())).unzip()
}

fn complete_remote(_: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    AGENT_VERBS.iter().map(|&(a, d)| (a.to_string(), d.to_string())).unzip()
}

fn complete_theme(_: &CompleteCtx) -> (Vec<String>, Vec<String>) {
    use crate::theme::Origin;
    crate::theme::available()
        .into_iter()
        .map(|e| {
            let tone = match e.dark {
                Some(true) => "dark",
                Some(false) => "light",
                None => "",
            };
            let from = match e.origin {
                Origin::Bundled => "",
                Origin::Custom => "~/.mu/themes",
                Origin::Terminal => "your terminal's colours",
                Origin::Omarchy => "omarchy's current theme",
            };
            (e.name, [tone, from].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · "))
        })
        .unzip()
}

pub(super) static HANDLERS: [Handler; 50] = [
    cmd("exit", |a, _| a.quit()),
    cmd("quit", |a, _| a.quit()),
    cmd("detach", |a, _| a.cmd_detach()),
    cmd("reconnect", |a, _| a.cmd_reconnect()),
    cmd("new", App::cmd_new),
    cmd("resume", |a, _| a.open_session_picker()),
    cmd("archive", App::cmd_archive).complete(|_| {
        [("when-finished", "Archive once the current work finishes"), ("cancel", "Cancel the pending archive")]
            .iter()
            .map(|&(a, d)| (a.to_string(), d.to_string()))
            .unzip()
    }),
    cmd("unarchive", App::cmd_unarchive),
    cmd("cd", App::cmd_cd),
    cmd("fork", |a, _| a.send(Command::Fork)),
    cmd("rewind", |a, _| a.send(Command::ListRewind)),
    cmd("retry", App::cmd_retry),
    cmd("debug", App::cmd_debug).complete(|_| names(["request".to_owned()])),
    cmd("handoff", App::cmd_handoff).complete(|_| strings(&["--local"])),
    cmd("roles", App::cmd_roles).complete(complete_roles),
    cmd("model", App::cmd_model),
    cmd("modelset", App::modelset_cmd).complete(complete_modelset),
    cmd("login", App::login).complete(complete_login),
    cmd("dependencies", App::cmd_dependencies),
    cmd("logout", App::logout_cmd).complete(complete_logout),
    cmd("web", |a, _| a.start_web_wizard(None)),
    cmd("thinking", App::cmd_thinking).complete(|_| names(Thinking::NAMES.iter().map(|s| s.to_string()))),
    cmd("permissions", App::cmd_permissions).complete(|_| names(PermissionMode::NAMES.iter().map(|s| s.to_string()))),
    cmd("compact", App::cmd_compact),
    cmd("review", App::cmd_review),
    cmd("refresh", App::cmd_refresh),
    cmd("reload", App::cmd_reload),
    cmd("session", App::cmd_session),
    cmd("rename", App::cmd_rename),
    cmd("todo", |a, _| a.show_todo()),
    cmd("skills", App::cmd_skills),
    cmd("plugins", App::cmd_plugins),
    cmd("theme", App::cmd_theme).complete(complete_theme),
    cmd("mcp", App::mcp_cmd).complete(|_| MCP_SUBCOMMANDS.iter().map(|&(a, d)| (a.to_string(), d.to_string())).unzip()),
    cmd("context", App::context_cmd)
        .complete(|_| CONTEXT_SUBCOMMANDS.iter().map(|&(a, d)| (a.to_string(), d.to_string())).unzip()),
    cmd("hotkeys", |a, _| a.notice(HOTKEYS)),
    cmd("copy", App::copy_cmd).complete(|_| strings(&["code", "cmd", "link", "local"])),
    cmd("reply", |a, _| a.open_reply()),
    cmd("open", App::open_cmd),
    cmd("image", App::image_cmd),
    cmd("upload", App::upload_cmd),
    cmd("jobs", App::jobs_cmd).complete(|_| strings(&["kill"])),
    cmd("usage", |a, _| a.open_usage()),
    cmd("agents", App::agents_cmd).complete(complete_agents),
    cmd("remote", App::remote_cmd).complete(complete_remote),
    cmd("schedule", App::schedule_cmd).complete(|_| strings(&["list", "cancel"])),
    cmd("plans", |a, _| a.send(Command::ListPlans)),
    cmd("memory", |a, _| a.open_memory()),
    cmd("deliver", App::cmd_deliver),
    cmd("move", App::move_cmd).complete(|_| strings(&["local"])),
];

pub(super) fn find(name: &str) -> Option<Builtin> {
    mu_front::commands::find(name)?;
    Some(Builtin { handler: HANDLERS.iter().find(|h| h.name == name)? })
}

pub(crate) use mu_front::commands::is_builtin;

/// `mu://reference/interactive.md`: the built-in slash commands and the key bindings.
pub fn interactive_reference() -> String {
    let mut s = String::from(
        "# Interactive use\n\n## Slash commands\n\nBuilt in; commands, skills (`/skill:<name>`) and agents you add are listed in `mu://state/context.md`.\n\n",
    );
    for c in &COMMANDS {
        let arg = if c.needs_arg { " <arg>" } else { "" };
        s.push_str(&format!("- `/{}{arg}`: {}\n", c.name, c.desc));
    }
    s.push_str("\n### `/mcp` subcommands\n\n");
    for (name, desc) in MCP_SUBCOMMANDS {
        s.push_str(&format!("- `/mcp {name}`: {desc}\n"));
    }
    s.push_str("\n### `/context` subcommands\n\n");
    for (name, desc) in CONTEXT_SUBCOMMANDS {
        s.push_str(&format!("- `/context {name}`: {desc}\n"));
    }
    s.push_str("\n## Key bindings\n\n```\n");
    s.push_str(HOTKEYS);
    s.push_str("\n```\n");
    s
}

fn context_limit_args() -> SubArgs {
    let (items, descs) = CONTEXT_LIMITS.iter().map(|&(a, d)| (a.to_string(), d.to_string())).unzip();
    SubArgs { arg: "limit".into(), items, descs }
}

/// The completion list of the composer: the built-in commands with their arguments, then the
/// commands and skills that come from the context.
pub(crate) fn command_entries(ctx: &Context, cfg: &Configs, custom_ids: &[String]) -> Vec<Entry> {
    let cc = CompleteCtx { ctx, cfg, custom_ids };
    let mut commands: Vec<Entry> = COMMANDS
        .iter()
        .filter_map(|c| HANDLERS.iter().find(|h| h.name == c.name).map(|h| (c, h)))
        .map(|(c, h)| {
            let (args, arg_descs) = h.complete.map(|f| f(&cc)).unwrap_or_default();
            let sub = if c.name == "context" { vec![context_limit_args()] } else { vec![] };
            Entry {
                name: c.name.into(),
                desc: c.desc.into(),
                needs_arg: c.needs_arg,
                args,
                arg_descs,
                paths: c.paths,
                sub,
            }
        })
        .collect();
    commands.extend(ctx.commands.iter().map(|c| Entry {
        name: c.name.clone(),
        desc: c.description.clone(),
        needs_arg: false,
        args: vec![],
        arg_descs: vec![],
        paths: false,
        sub: vec![],
    }));
    commands.extend(ctx.modes.iter().filter(|m| m.command && !is_builtin(&m.name)).map(|m| Entry {
        name: m.name.clone(),
        desc: m.description.clone(),
        needs_arg: false,
        args: vec![],
        arg_descs: vec![],
        paths: false,
        sub: vec![],
    }));
    commands.extend(ctx.skills.iter().map(|s| Entry {
        name: format!("skill:{}", s.name),
        desc: s.description.clone(),
        needs_arg: false,
        args: vec![],
        arg_descs: vec![],
        paths: false,
        sub: vec![],
    }));
    commands
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_a_handler() {
        let mut handlers: Vec<_> = HANDLERS.iter().map(|h| h.name).collect();
        let mut commands: Vec<_> = COMMANDS.iter().map(|c| c.name).collect();
        handlers.sort_unstable();
        commands.sort_unstable();
        assert_eq!(handlers, commands);
    }

    #[test]
    fn context_limit_completes_its_two_values() {
        let entries = command_entries(&Context::default(), &Configs::default(), &[]);
        let context = entries.iter().find(|e| e.name == "context").unwrap();
        assert!(context.args.iter().any(|a| a == "limit"));
        let limit = context.sub.iter().find(|s| s.arg == "limit").unwrap();
        assert_eq!(limit.items, ["max", "reset"]);
    }

    #[test]
    fn the_reference_lists_every_command() {
        let r = interactive_reference();
        for c in &COMMANDS {
            assert!(r.contains(&format!("`/{}", c.name)), "/{} is missing", c.name);
        }
        assert!(!r.contains("`/switch"));
        assert!(find("switch").is_none());
    }
}
