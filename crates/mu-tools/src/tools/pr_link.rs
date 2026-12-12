//! The `pr_link` tool: tells mu a pull request belongs to this session (or no longer does). It reads and
//! writes nothing itself; the agent records the link in the session when it sees `prLink` in the details.

use super::Tools;
use mu_base::prlink::parse_pr_target;
use mu_base::tool::ToolOutput;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Args {
    pub(crate) pr: String,
    #[serde(default)]
    pub(crate) unlink: bool,
}

pub fn description() -> &'static str {
    "Link a pull request to this session so mu shows it next to the session, or unlink it. Use it for a PR you did not open with `gh pr create` (that one is linked on its own). Records session metadata only; no network."
}

pub fn schema() -> Value {
    json!({"type":"object","properties":{
        "pr":{"type":"string","description":"A PR URL (https://github.com/owner/repo/pull/N) or `owner/repo#N`"},
        "unlink":{"type":"boolean","description":"Remove the link instead; default false"}},
        "required":["pr"]})
}

impl Tools {
    pub fn pr_link(&self, a: Args) -> ToolOutput {
        let Some(t) = parse_pr_target(&a.pr) else {
            return ToolOutput::err(format!("`{}` is not a PR URL or `owner/repo#N`", a.pr));
        };
        let verb = if a.unlink { "Unlinked" } else { "Linked" };
        let text = format!(
            "{verb} {}/{}#{} {} this session.",
            t.owner,
            t.name,
            t.number,
            if a.unlink { "from" } else { "to" }
        );
        let mut o = ToolOutput::ok(text.clone()).with_display(text);
        o.details = Some(json!({"prLink": {
            "host": t.host, "owner": t.owner, "name": t.name, "number": t.number, "unlink": a.unlink}}));
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(v: Value) -> ToolOutput {
        Tools::for_test().pr_link(serde_json::from_value(v).unwrap())
    }

    #[test]
    fn a_url_or_slug_hands_the_pr_to_the_agent() {
        for pr in ["https://github.com/acme/widget/pull/7", "acme/widget#7"] {
            let o = run(json!({"pr": pr}));
            assert!(!o.is_error, "{}", o.text);
            assert_eq!(
                o.details,
                Some(json!({"prLink": {"host":"github.com","owner":"acme","name":"widget","number":7,"unlink":false}}))
            );
        }
    }

    #[test]
    fn unlink_says_so_and_a_bad_target_is_an_error() {
        let o = run(json!({"pr": "acme/widget#7", "unlink": true}));
        assert_eq!(o.details.unwrap()["prLink"]["unlink"], true);
        assert!(o.text.starts_with("Unlinked"), "{}", o.text);
        let bad = run(json!({"pr": "7"}));
        assert!(bad.is_error && bad.details.is_none(), "{}", bad.text);
    }
}
