//! Parsing for `/context`: session limits and trusted import directories.

use crate::mcp::cmd::split_words;

#[derive(Debug, PartialEq)]
pub enum ContextCmd {
    List,
    /// A directory, or `None` for the directories of the imports refused now.
    Trust(Option<String>),
    Untrust(String),
    Limit(bool),
    Help,
}

pub const USAGE: &str = "\
/context                      list the directories context files may @-import from
/context trust [DIR]          trust DIR (everything under it, symlinks resolved); without one, the
                              directories of the @-imports refused now
/context untrust DIR          stop trusting DIR
/context limit max            use this model's full window in this session
/context limit reset          restore configured limits for this model
/context help                 show this help
/ and your home directory (or a directory that contains it) cannot be trusted.";

pub fn parse(arg: &str) -> Result<ContextCmd, String> {
    let words = split_words(arg)?;
    let Some((sub, rest)) = words.split_first() else { return Ok(ContextCmd::List) };
    match (sub.as_str(), rest) {
        ("list" | "ls", []) => Ok(ContextCmd::List),
        ("help" | "-h" | "--help" | "?", []) => Ok(ContextCmd::Help),
        ("limit", [value]) if value == "max" => Ok(ContextCmd::Limit(true)),
        ("limit", [value]) if value == "reset" => Ok(ContextCmd::Limit(false)),
        ("limit", _) => Err("usage: /context limit max|reset".into()),
        ("trust", []) => Ok(ContextCmd::Trust(None)),
        ("trust", [dir]) => Ok(ContextCmd::Trust(Some(dir.clone()))),
        ("untrust", [dir]) => Ok(ContextCmd::Untrust(dir.clone())),
        ("list" | "ls" | "help", _) => Err(format!("usage: /context {sub}")),
        ("trust", _) => Err("usage: /context trust [DIR]".into()),
        ("untrust", _) => Err("usage: /context untrust DIR".into()),
        (other, _) => Err(format!("unknown /context subcommand `{other}` (try /context help)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<ContextCmd, String> {
        parse(s)
    }

    #[test]
    fn subcommands() {
        assert_eq!(p(""), Ok(ContextCmd::List));
        assert_eq!(p("list"), Ok(ContextCmd::List));
        assert_eq!(p("help"), Ok(ContextCmd::Help));
        assert_eq!(p("limit max"), Ok(ContextCmd::Limit(true)));
        assert_eq!(p("limit reset"), Ok(ContextCmd::Limit(false)));
        for bad in ["limit", "limit 270000", "limit max extra"] {
            assert_eq!(p(bad), Err("usage: /context limit max|reset".into()));
        }
        assert_eq!(p("trust"), Ok(ContextCmd::Trust(None)));
        assert_eq!(p("trust ~/notes"), Ok(ContextCmd::Trust(Some("~/notes".into()))));
        assert_eq!(p("trust '/a b/c'"), Ok(ContextCmd::Trust(Some("/a b/c".into()))));
        assert_eq!(p("untrust /x"), Ok(ContextCmd::Untrust("/x".into())));
    }

    #[test]
    fn bad_input_says_how_to_use_it() {
        assert!(p("untrust").unwrap_err().contains("usage: /context untrust"));
        assert!(p("trust a b").unwrap_err().contains("usage: /context trust"));
        assert!(p("list x").unwrap_err().contains("usage: /context list"));
        assert!(p("frob").unwrap_err().contains("unknown /context subcommand `frob`"));
        assert!(p("trust 'open").is_err());
    }
}
