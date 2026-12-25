//! The `archive` tool: the model declares the work done. It changes nothing itself; the agent stages
//! the intent when it sees `archive` in the details and writes the result text.

use super::Tools;
use mu_base::lifecycle::AgentAction;
use mu_base::tool::{ToolDef, ToolOutput};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub struct Args {
    action: AgentAction,
}

pub fn def() -> ToolDef {
    ToolDef {
        name: "archive".into(),
        description: "File this session away once its work is done. Call it only after the requested work is complete and checked, then write your normal final answer. `offer` puts an Archive action under that answer for the user to decide. `archive` files the session when the turn succeeds, and is allowed only in a workflow the user invoked that grants it; otherwise it is refused and you should `offer`. The call only stages this: nothing is archived yet, and further tool calls, a question to the user, new input or a failed turn withdraw it. Archiving never stops work or deletes anything.".into(),
        schema: json!({"type":"object","properties":{
            "action":{"type":"string","enum":["offer","archive"]}},
            "required":["action"],"additionalProperties":false}),
    }
}

impl Tools {
    pub fn archive(&self, a: Args) -> ToolOutput {
        let mut o = ToolOutput::ok("");
        o.details = Some(json!({"archive": a.action}));
        o
    }
}
