//! Slash commands over ACP: the ones that work without a terminal UI, advertised with
//! `available_commands_update` and run when a prompt starts with them.

use mu_front::context_cmd::{self, ContextCmd};
use mu_tools::context::Context;

const CONTEXT_LIMIT_HINT: &str = "limit max|reset";

/// Built-in commands that mean something here: name, description, input hint.
const BUILTIN: [(&str, &str, Option<&str>); 4] = [
    ("compact", "Compact the context", Some("what to keep")),
    ("review", "Review changes against the approved plan", Some("focus")),
    ("rename", "Rename this session", Some("title")),
    ("context", "Set the context limit for this model in this session", Some(CONTEXT_LIMIT_HINT)),
];

/// A slash command advertised to an ACP client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommandInfo {
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
}

/// What a prompt asks for.
#[derive(Debug, PartialEq)]
pub(super) enum Parsed {
    /// Not a command, or one this side does not know: sent to the model as typed.
    Plain,
    /// An expanded skill or prompt template, sent to the model in place of the command.
    Prompt(String),
    Compact(Option<String>),
    Review(Option<String>),
    /// Enters a mode; with a prompt it also runs the text in it, without one the turn ends.
    Mode {
        name: String,
        prompt: Option<String>,
    },
    Rename(String),
    SetContextLimit(bool),
    /// Answered at once, without the model.
    Reply(String),
}

fn command(name: &str, description: &str, hint: Option<&str>) -> CommandInfo {
    CommandInfo { name: name.into(), description: description.into(), hint: hint.map(Into::into) }
}

/// The commands a client can offer: the built-ins above, the modes, prompt templates and skills.
pub(super) fn available(ctx: &Context) -> Vec<CommandInfo> {
    let mut out: Vec<CommandInfo> = BUILTIN.iter().map(|(n, d, h)| command(n, d, *h)).collect();
    out.extend(ctx.modes.iter().filter(|m| m.command).map(|m| command(&m.name, &m.description, Some("prompt"))));
    out.extend(ctx.commands.iter().map(|c| command(&c.name, &c.description, Some("arguments"))));
    out.extend(ctx.skills.iter().map(|s| command(&format!("skill:{}", s.name), &s.description, Some("arguments"))));
    out
}

pub(super) fn parse(ctx: &Context, text: &str) -> Parsed {
    let Some(cmd) = text.trim().strip_prefix('/') else { return Parsed::Plain };
    let (name, arg) = cmd.split_once(char::is_whitespace).map_or((cmd, ""), |(n, a)| (n, a.trim()));
    let some = |a: &str| (!a.is_empty()).then(|| a.to_string());
    match name {
        "compact" => Parsed::Compact(some(arg)),
        "review" => Parsed::Review(some(arg)),
        "rename" if arg.is_empty() => Parsed::Reply("usage: /rename <title>".into()),
        "rename" => Parsed::Rename(arg.into()),
        "context" => match context_cmd::parse(arg) {
            Ok(ContextCmd::Limit(max)) => Parsed::SetContextLimit(max),
            _ => Parsed::Reply(format!("usage: /context {CONTEXT_LIMIT_HINT}")),
        },
        _ => {
            if ctx.mode(name).is_some_and(|m| m.command) {
                Parsed::Mode { name: name.into(), prompt: some(arg) }
            } else if let Some(sk) = name.strip_prefix("skill:") {
                match ctx.skill_prompt(sk, arg) {
                    Some(p) => Parsed::Prompt(p),
                    None => Parsed::Reply(format!("unknown skill {sk}")),
                }
            } else if let Some(c) = ctx.commands.iter().find(|c| c.name == name) {
                Parsed::Prompt(c.expand(arg))
            } else {
                Parsed::Plain
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_tools::context::SlashCommand;

    fn ctx() -> Context {
        Context {
            modes: mu_tools::context::builtin_modes(),
            commands: vec![SlashCommand {
                name: "fix".into(),
                body: "Fix $1 carefully".into(),
                description: "Fix a thing".into(),
                pi: false,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn built_ins_templates_and_skills_are_advertised_with_hints() {
        let a = available(&ctx());
        let names: Vec<&str> = a.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["compact", "review", "rename", "context", "plan", "fix"]);
        assert_eq!(a[0].hint.as_deref(), Some("what to keep"));
        assert_eq!(a[4].hint.as_deref(), Some("prompt"));
        assert_eq!(a[5].description, "Fix a thing");
    }

    #[test]
    fn a_prompt_starting_with_a_command_runs_it() {
        let c = ctx();
        assert_eq!(parse(&c, "/compact keep the API"), Parsed::Compact(Some("keep the API".into())));
        assert_eq!(parse(&c, "  /compact  "), Parsed::Compact(None));
        assert_eq!(parse(&c, "/review"), Parsed::Review(None));
        assert_eq!(
            parse(&c, "/plan add a flag"),
            Parsed::Mode { name: "plan".into(), prompt: Some("add a flag".into()) }
        );
        assert_eq!(parse(&c, "/plan"), Parsed::Mode { name: "plan".into(), prompt: None });
        assert_eq!(parse(&c, "/rename New title"), Parsed::Rename("New title".into()));
        assert!(matches!(parse(&c, "/rename"), Parsed::Reply(m) if m.contains("usage")));
        assert_eq!(parse(&c, "/fix the bug"), Parsed::Prompt("Fix the carefully".into()));
    }

    #[test]
    fn context_limit_is_advertised_in_both_protocols() {
        let c = ctx();
        let v1 = serde_json::to_value(super::super::v1::available_commands(&c)).unwrap();
        let v2 = serde_json::to_value(super::super::v2::available_commands(&c)).unwrap();
        for commands in [v1, v2] {
            let command = commands.as_array().unwrap().iter().find(|c| c["name"] == "context").unwrap();
            assert_eq!(command["input"]["hint"], "limit max|reset");
        }
    }

    #[test]
    fn context_limit_parses_only_local_actions_and_replies() {
        let c = ctx();
        assert_eq!(parse(&c, "/context limit max"), Parsed::SetContextLimit(true));
        assert_eq!(parse(&c, "/context limit reset"), Parsed::SetContextLimit(false));
        for text in [
            "/context",
            "/context limit",
            "/context limit 270000",
            "/context limit max extra",
            "/context limit 'max",
            "/context trust /tmp",
            "/context help",
        ] {
            assert_eq!(parse(&c, text), Parsed::Reply("usage: /context limit max|reset".into()), "{text}");
        }
    }

    #[test]
    fn anything_else_goes_to_the_model_as_typed() {
        let c = ctx();
        for t in ["hello", "/etc/hosts is odd", "/unknown thing", "a /compact b", ""] {
            assert_eq!(parse(&c, t), Parsed::Plain, "{t}");
        }
        assert!(matches!(parse(&c, "/skill:nope x"), Parsed::Reply(m) if m.contains("unknown skill nope")));
    }
}
