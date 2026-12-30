//! The built-in slash commands and shared argument policy. Front ends handle the resulting actions.

use crate::{agent_view::AgentView, text::markdown};

pub struct Command {
    pub name: &'static str,
    pub desc: &'static str,
    /// Enter on the bare name in the completion menu completes it and waits, instead of running it.
    pub needs_arg: bool,
    /// May run while a turn is in progress.
    pub busy_ok: bool,
    /// The argument is a directory path, completed from the host's file system (`Entry::paths`).
    pub paths: bool,
}

const fn cmd(name: &'static str, desc: &'static str) -> Command {
    Command { name, desc, needs_arg: false, busy_ok: false, paths: false }
}

impl Command {
    const fn needs_arg(mut self) -> Self {
        self.needs_arg = true;
        self
    }

    const fn busy_ok(mut self) -> Self {
        self.busy_ok = true;
        self
    }

    const fn paths(mut self) -> Self {
        self.paths = true;
        self
    }
}

pub static COMMANDS: [Command; 50] = [
    cmd("exit", "Exit mu"),
    cmd("quit", "Exit mu"),
    cmd("detach", "Leave the agent running and close this client").busy_ok(),
    cmd("reconnect", "Connect to the agent again now, without waiting out the pause").busy_ok(),
    cmd("new", "Start a new session"),
    cmd("resume", "Resume a session from this directory"),
    cmd("archive", "Archive this session, or accept the agent's offer to [when-finished | cancel]").busy_ok(),
    cmd("unarchive", "Return this archived session to the active ones").busy_ok(),
    cmd("cd", "Change the working directory [dir]; shows it without one").paths(),
    cmd("fork", "Continue in a copy of this session; the original stays as it is"),
    cmd("rewind", "Go back to before an earlier prompt, or to after an earlier reply"),
    cmd("retry", "Resend the last request after a failed or aborted turn"),
    cmd("debug", "Report on the latest model request [request]").needs_arg().busy_ok(),
    cmd("handoff", "Start a new session with a brief of this one, made without a model [--local]").needs_arg(),
    cmd("roles", "Edit saved model roles [@role]").busy_ok(),
    cmd("model", "Switch this session's model; applies at the next step if busy").busy_ok(),
    cmd("modelset", "Switch model sets [name | new | delete | rename | import]").busy_ok(),
    cmd("login", "Sign in with ChatGPT, add an API key, or add a custom endpoint").busy_ok(),
    cmd("logout", "Remove a stored API key, or sign out of ChatGPT").busy_ok(),
    cmd("web", "Choose the web search backend").busy_ok(),
    cmd("dependencies", "Manage optional apps and gateways on this host").busy_ok(),
    cmd("thinking", "Set the thinking level").busy_ok(),
    cmd("permissions", "Show or set tool permissions: ask, edits or yolo").busy_ok(),
    cmd("compact", "Compact the context [focus]; runs at the next step if busy").busy_ok(),
    cmd("review", "Review changes against the approved plan [focus]"),
    cmd("refresh", "Refresh Git and gateway quota status").busy_ok(),
    cmd("reload", "Reload config.toml and models.toml from disk").busy_ok(),
    cmd("session", "Show the session file, title and local:// directory").busy_ok(),
    cmd("rename", "Rename this session").needs_arg().busy_ok(),
    cmd("move", "Move this session and its Git workspace to a trusted remote or local").needs_arg(),
    cmd("todo", "Show the todo list").busy_ok(),
    cmd("skills", "List skills").busy_ok(),
    cmd("plugins", "List plugins").busy_ok(),
    cmd("theme", "Pick a colour theme, previewed live, and save it [name]").busy_ok(),
    cmd("mcp", "Manage MCP servers (picker; or add, import, remove, enable, test…)").busy_ok(),
    cmd("context", "Context limit and @-import directories [limit max|reset | trust [dir] | untrust dir | list]")
        .busy_ok(),
    cmd("hotkeys", "Show key bindings").busy_ok(),
    cmd("copy", "Copy a reply, code block or command").busy_ok(),
    cmd("reply", "Quote parts of the last reply into the composer").busy_ok(),
    cmd("open", "Open a file of the agent's machine here [path]; no path lists touched or mentioned files").busy_ok(),
    cmd("image", "Attach an image file").needs_arg().busy_ok(),
    cmd("upload", "Send files of this machine to the agent's session (when attached)").needs_arg().busy_ok(),
    cmd("jobs", "Show background jobs and other mu sessions").busy_ok(),
    cmd("usage", "Show profile costs, tokens and provider limits").busy_ok(),
    cmd("agents", "List mu agents here and on other machines [stop | cancel | notify | attach <id> …]").busy_ok(),
    cmd(
        "remote",
        "List agents on your remotes, start one or act on one, update mu there [new <remote> | stop | cancel | notify | attach <id> | update [<remote>|--all] | status [<remote>] …]",
    )
    .busy_ok(),
    cmd("schedule", "Send a prompt later [<delay> <prompt> | list | cancel [N|all]]").needs_arg().busy_ok(),
    cmd("plans", "Approve, refine or drop a parked plan"),
    cmd("memory", "Show and edit memory: files, notes and history; revert a commit").busy_ok(),
    cmd("deliver", "Implement, review and commit a parked plan in a worktree [id]"),
];

/// `/mcp` subcommands for the completion menu, with what each does. The names that need a server
/// open the server picker when typed bare.
pub const MCP_SUBCOMMANDS: [(&str, &str); 13] = [
    ("add", "Add a server: discovered, popular or custom"),
    ("import", "Copy servers other tools have configured"),
    ("list", "Show servers and their state"),
    ("enable", "Turn a server on"),
    ("disable", "Turn a server off"),
    ("remove", "Delete a server from the config"),
    ("test", "Reconnect a server and list its tools"),
    ("reconnect", "Restart a server and refresh its tools"),
    ("login", "Sign in to a server that uses OAuth"),
    ("reload", "Re-read the config files"),
    ("trust", "Start this project's MCP servers"),
    ("untrust", "Stop trusting this project's MCP servers"),
    ("help", "Show the syntax"),
];

/// `/context` subcommands for the completion menu, with what each does.
pub const CONTEXT_SUBCOMMANDS: [(&str, &str); 5] = [
    ("limit", "Use the model's maximum context (max) or the configured limit (reset)"),
    ("list", "Show the trusted directories"),
    ("trust", "Trust a directory, or those of the refused @-imports"),
    ("untrust", "Stop trusting a directory"),
    ("help", "Show the syntax"),
];

pub const CONTEXT_LIMITS: [(&str, &str); 2] = [
    ("max", "The largest window the provider advertises for this model"),
    ("reset", "The configured limits for this model"),
];

/// What a front end says when a command that needs an idle session is given during a turn.
pub const BUSY: &str = "a turn is running — wait for it to finish, or Esc to abort";

/// The refusal for running `/name arg` while a turn is in progress: a built-in that needs an idle
/// session is refused. Non-built-ins (skills, custom commands) return `None` so the front end can
/// expand them first — prompt expansions steer the running turn, while mode switches are refused.
pub fn busy_refusal(name: &str, arg: &str, running: bool) -> Option<&'static str> {
    if !running {
        return None;
    }
    let c = find(name)?;
    if c.busy_ok || (name == "cd" && arg.trim().is_empty()) { None } else { Some(BUSY) }
}

pub fn find(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

pub fn is_builtin(name: &str) -> bool {
    find(name).is_some()
}

#[derive(Debug, PartialEq, Eq)]
pub enum CopyTarget {
    Text(String),
    CreateLocalDir(String),
    Notice(&'static str),
    Usage(&'static str),
}

/// Resolves an argument to `/copy` without touching the filesystem or clipboard. A bare `/copy` opens the picker.
pub fn copy_target(agent: &AgentView, arg: &str, is_remote: bool) -> CopyTarget {
    let (text, empty) = match arg {
        "code" => (
            agent.replies().iter().rev().find_map(|r| markdown::code_blocks(r).pop().map(|(_, body)| body)),
            "No code block to copy.",
        ),
        "cmd" | "command" => (agent.bash_cmds.last().cloned(), "No command to copy."),
        "link" | "url" => (agent.replies().iter().rev().find_map(|r| markdown::links(r).pop()), "No link to copy."),
        "local" => {
            return match &agent.status.local_dir {
                None => CopyTarget::Notice("No session yet, so there is no session directory."),
                Some(_) if is_remote => CopyTarget::Notice("Cannot create the session directory on a remote host."),
                Some(dir) => CopyTarget::CreateLocalDir(dir.clone()),
            };
        }
        _ => return CopyTarget::Usage("Usage: /copy [code|cmd|link|local]"),
    };
    text.map_or(CopyTarget::Notice(empty), CopyTarget::Text)
}

pub fn copied_text_notice(text: &str) -> String {
    let count = text.chars().count();
    let unit = if count == 1 { "char" } else { "chars" };
    format!("Copied {count} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::AgentEvent;

    #[test]
    fn copy_uses_the_last_code_block_command_or_link() {
        let mut agent = AgentView::new(false, false);
        for reply in [
            "```sh\nold\n```\nhttps://example.test/old",
            "```sh\nfirst\n```\n\n```sh\nlast\n```\n\nhttps://example.test/first and https://example.test/last.",
            "No code or links here.",
        ] {
            agent.on_event(AgentEvent::Text(reply.into()));
            agent.on_event(AgentEvent::BlockEnd);
        }
        agent.bash_cmds = vec!["old command".into(), "last command".into()];
        for (arg, want) in [
            ("code", "last\n"),
            ("cmd", "last command"),
            ("command", "last command"),
            ("link", "https://example.test/last"),
            ("url", "https://example.test/last"),
        ] {
            assert_eq!(copy_target(&agent, arg, true), CopyTarget::Text(want.into()), "{arg}");
        }
    }

    #[test]
    fn copy_reports_missing_content_and_invalid_arguments() {
        let agent = AgentView::new(false, false);
        for (arg, notice) in [
            ("code", "No code block to copy."),
            ("command", "No command to copy."),
            ("url", "No link to copy."),
            ("local", "No session yet, so there is no session directory."),
        ] {
            assert_eq!(copy_target(&agent, arg, false), CopyTarget::Notice(notice), "{arg}");
        }
        assert_eq!(copy_target(&agent, "other", false), CopyTarget::Usage("Usage: /copy [code|cmd|link|local]"));
    }

    #[test]
    fn copy_local_only_offers_to_create_a_directory_on_this_host() {
        let mut agent = AgentView::new(false, false);
        let dir = "/home/tester/session data";
        agent.status.local_dir = Some(dir.into());
        assert_eq!(copy_target(&agent, "local", false), CopyTarget::CreateLocalDir(dir.into()));
        assert_eq!(
            copy_target(&agent, "local", true),
            CopyTarget::Notice("Cannot create the session directory on a remote host.")
        );
    }

    #[test]
    fn names_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in &COMMANDS {
            assert!(seen.insert(c.name), "{} is listed twice", c.name);
        }
    }

    #[test]
    fn commands_that_work_bare_do_not_wait_for_an_argument() {
        for name in ["permissions", "mcp", "model", "jobs", "usage", "copy", "theme", "open"] {
            assert!(!find(name).unwrap().needs_arg, "/{name} runs without an argument");
        }
        for name in ["debug", "rename", "move", "image", "upload", "schedule", "handoff"] {
            assert!(find(name).unwrap().needs_arg, "/{name} needs an argument");
        }
    }

    #[test]
    fn the_commands_that_run_during_a_turn() {
        let busy: Vec<&str> = COMMANDS.iter().filter(|c| c.busy_ok).map(|c| c.name).collect();
        assert_eq!(
            busy,
            [
                "detach",
                "reconnect",
                "archive",
                "unarchive",
                "debug",
                "roles",
                "model",
                "modelset",
                "login",
                "logout",
                "web",
                "dependencies",
                "thinking",
                "permissions",
                "compact",
                "refresh",
                "reload",
                "session",
                "rename",
                "todo",
                "skills",
                "plugins",
                "theme",
                "mcp",
                "context",
                "hotkeys",
                "copy",
                "reply",
                "open",
                "image",
                "upload",
                "jobs",
                "usage",
                "agents",
                "remote",
                "schedule",
                "memory",
            ]
        );
    }

    #[test]
    fn busy_refusal_allows_read_only_config_bare_cd_and_custom_commands() {
        assert_eq!(busy_refusal("new", "", false), None);
        assert_eq!(busy_refusal("new", "", true), Some(BUSY));
        assert_eq!(busy_refusal("model", "", true), None);
        assert_eq!(busy_refusal("model", "@writer", true), None);
        assert_eq!(busy_refusal("roles", "", true), None);
        assert_eq!(busy_refusal("roles", "@default", true), None);
        assert_eq!(busy_refusal("hotkeys", "", true), None);
        assert_eq!(busy_refusal("cd", "", true), None);
        assert_eq!(busy_refusal("cd", "   ", true), None);
        assert_eq!(busy_refusal("cd", "/tmp", true), Some(BUSY));
        assert_eq!(busy_refusal("context", "list", true), None);
        assert_eq!(busy_refusal("memory", "", true), None);
        assert_eq!(busy_refusal("skill:review", "", true), None);
        assert_eq!(busy_refusal("my-prompt", "arg", true), None);
    }
}
