//! What the first request of a fresh session sends, assembled the way the turn assembles it.

use super::*;

pub struct Rendered {
    pub system: String,
    /// The tool declarations sent with it, in the order they are offered.
    pub tools: Vec<ToolDef>,
}

impl Rendered {
    /// Approximate tokens of the system prompt.
    pub fn system_tokens(&self) -> u64 {
        estimate_tokens(&self.system)
    }
}

fn declared(v: Vec<Value>) -> Vec<ToolDef> {
    v.into_iter()
        .map(|mut d| ToolDef {
            name: d["name"].as_str().unwrap_or_default().to_string(),
            description: d["description"].as_str().unwrap_or_default().to_string(),
            schema: d["inputSchema"].take(),
        })
        .collect()
}

impl Agent {
    /// Runs what precedes a first request (plugin hooks, MCP listing) without a session: nothing is
    /// saved and no model is called.
    pub(crate) async fn render_fresh(&mut self) -> Rendered {
        self.sync_plugin_session();
        if self.lifecycle.interactive() {
            self.lifecycle.preview();
        }
        self.session_start_hook().await;
        self.prompt_submit_hook("").await;
        let model = self.model.model.clone();
        if !model.is_antigravity() && !model.is_codex() {
            self.discover_turn_tools(&CancellationToken::new()).await;
        }
        let (system, tools) = if model.is_claude_code() {
            (self.system_claude(), self.tool_defs())
        } else if model.is_antigravity() {
            (self.system_antigravity(), declared(self.antigravity_mcp_tool_defs()))
        } else if model.is_codex() {
            (self.codex_developer_instructions(), declared(self.codex_mcp_tool_defs()))
        } else {
            (self.system_for(&model), self.tool_defs())
        };
        Rendered { system, tools }
    }
}
