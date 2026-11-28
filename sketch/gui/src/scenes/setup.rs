//! Scenes for this area of docs/design/gui-sketch.md, "Not sketched yet": the setup flows in the floating panel
//! (`views/setup`) and the Settings window's panes (`views/settings`, opened by `MU_SKETCH_SETTINGS`). Session ids
//! start at `BASE`: the local host's session, and a devbox session for the flows that act there.
use crate::data::{self, AgentState, Session, SessionId};
use crate::shell::{Place, Scene, Tab, View};
use crate::views::ViewCtx;
use crate::views::setup::{custom, login, mcp, memory, models, offers, signin, state, themes, web};
use gpui::AnyElement;

pub const BASE: SessionId = 400;
/// The session on the local host: the flows that open with no session focused act here too.
const LOCAL: SessionId = BASE;
/// A session on the devbox, the remote host the MCP, state and offer flows act on.
const DEVBOX: SessionId = BASE + 1;

/// A flow in the floating panel over one session tile. The tab is the scene's name without its "Setup: " prefix.
fn over(name: &'static str, render: fn(&ViewCtx) -> AnyElement, s: SessionId) -> Scene {
    Scene::new(name, vec![Tab::single(&name[7..], View::Session(s))]).with_overlay(render, s, Place::Centre)
}

pub fn scenes() -> Vec<Scene> {
    vec![
        // 7d: the login picker and the key flow.
        over("Setup: log in", login::picker, LOCAL),
        over("Setup: log in rejected", login::rejected, LOCAL),
        over("Setup: API key menu", login::menu, LOCAL),
        over("Setup: API key choose", login::choose, LOCAL),
        over("Setup: API key paste", login::paste, LOCAL),
        over("Setup: API key command", login::command, LOCAL),
        over("Setup: API key checking", login::checking, LOCAL),
        over("Setup: API key no answer", login::no_answer, LOCAL),
        over("Setup: API key chat use", login::chat_use, LOCAL),
        over("Setup: log out", login::logout, DEVBOX),
        // The sign-in screen: ChatGPT, MCP OAuth, gateway sign-in.
        over("Setup: sign-in link", signin::link_step, LOCAL),
        over("Setup: MCP login", signin::mcp_link, DEVBOX),
        over("Setup: sign-in risk", signin::risk, LOCAL),
        over("Setup: sign-in done", signin::done, LOCAL),
        over("Setup: sign-in nothing stored", signin::nothing_stored, LOCAL),
        over("Setup: sign-in error", signin::error, LOCAL),
        over("Setup: ChatGPT account", signin::account, LOCAL),
        over("Setup: another provider", signin::another_provider, LOCAL),
        // The custom endpoint panel.
        over("Setup: custom endpoint", custom::form, LOCAL),
        over("Setup: custom auth", custom::auth, LOCAL),
        over("Setup: custom models", custom::models, LOCAL),
        over("Setup: custom models failed", custom::listing_failed, LOCAL),
        over("Setup: custom limits", custom::limits, LOCAL),
        over("Setup: custom costs", custom::costs, LOCAL),
        over("Setup: custom field", custom::field_text, LOCAL),
        // Web search, from /web and from the agent.
        over("Setup: web search", web::picker, LOCAL),
        over("Setup: web search for agent", web::agent_request, LOCAL),
        over("Setup: web approve", web::approve, LOCAL),
        over("Setup: web done", web::done, LOCAL),
        over("Setup: web search key", login::paste, LOCAL),
        // Models.
        over("Setup: model roles", models::roles, LOCAL),
        over("Setup: model role", models::edit, LOCAL),
        over("Setup: role model", models::model, LOCAL),
        over("Setup: model sets", models::sets, LOCAL),
        // The theme picker: no scrim, so the preview is true.
        Scene::new("Setup: theme", vec![Tab::single("Theme", View::Session(LOCAL))]).with_overlay(
            themes::picker,
            LOCAL,
            Place::CentreClear,
        ),
        // MCP servers, on the devbox.
        over("Setup: MCP servers", mcp::list_servers, DEVBOX),
        over("Setup: MCP server actions", mcp::actions, DEVBOX),
        over("Setup: MCP source", mcp::source, DEVBOX),
        over("Setup: MCP presets", mcp::presets, DEVBOX),
        over("Setup: MCP parameter", mcp::parameter, DEVBOX),
        over("Setup: MCP command line", mcp::command_line, DEVBOX),
        over("Setup: MCP url", mcp::url, DEVBOX),
        over("Setup: MCP headers", mcp::headers, DEVBOX),
        over("Setup: MCP environment", mcp::environment, DEVBOX),
        over("Setup: MCP save to", mcp::save_to, DEVBOX),
        over("Setup: MCP name", mcp::name, DEVBOX),
        over("Setup: MCP summary", mcp::summary, DEVBOX),
        over("Setup: MCP import", mcp::import, DEVBOX),
        // Memory: the picker, history, a diff, the editor in a tile, and the external editor's wait.
        over("Setup: memory", memory::picker, LOCAL),
        over("Setup: memory history", memory::history, LOCAL),
        over("Setup: memory diff", memory::commit_diff, LOCAL),
        Scene::new(
            "Setup: memory editor",
            vec![Tab::pair("Memory", View::custom(memory::editor, LOCAL), View::Session(LOCAL))],
        ),
        Scene::new(
            "Setup: memory external",
            vec![Tab::pair("Memory", View::custom(memory::editor, LOCAL), View::Session(LOCAL))],
        )
        .with_overlay(memory::external, LOCAL, Place::Centre),
        // The state key at attach, and the set-up offer.
        over("Setup: passphrase", state::passphrase, DEVBOX),
        over("Setup: passphrase retry", state::retry, DEVBOX),
        over("Setup: passphrase refused", state::refused, DEVBOX),
        over("Setup: state key offer", state::offer, DEVBOX),
        // Startup offers, once per app start per host.
        over("Setup: import offer", offers::import, LOCAL),
        over("Setup: trust offer", offers::trust, DEVBOX),
    ]
}

pub fn sessions() -> Vec<Session> {
    vec![
        data::session(LOCAL, "Desktop app design", "local", "gui-design", AgentState::Idle),
        data::session(DEVBOX, "Fix flaky attach test", "devbox", "fix/attach", AgentState::Idle),
    ]
}
