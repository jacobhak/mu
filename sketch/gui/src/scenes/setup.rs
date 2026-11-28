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

/// One step of a flow: a tab whose overlay is the floating panel over one session tile.
fn step(title: &'static str, render: fn(&ViewCtx) -> AnyElement, s: SessionId) -> Tab {
    Tab::single(title, View::Session(s)).with_overlay(render, s, Place::Centre)
}

/// A flow, its steps as tabs (Cmd+Shift+] steps through them).
pub fn scenes() -> Vec<Scene> {
    vec![
        // 7d: the login picker, the key flow, and logging out.
        Scene::new(
            "Setup: log in",
            vec![
                step("Log in", login::picker, LOCAL),
                step("Log in rejected", login::rejected, LOCAL),
                step("API key menu", login::menu, LOCAL),
                step("API key choose", login::choose, LOCAL),
                step("API key paste", login::paste, LOCAL),
                step("API key command", login::command, LOCAL),
                step("API key checking", login::checking, LOCAL),
                step("API key no answer", login::no_answer, LOCAL),
                step("API key chat use", login::chat_use, LOCAL),
                step("Log out", login::logout, DEVBOX),
            ],
        ),
        // The sign-in screen: ChatGPT, MCP OAuth, gateway sign-in.
        Scene::new(
            "Setup: sign-in",
            vec![
                step("Sign-in link", signin::link_step, LOCAL),
                step("MCP login", signin::mcp_link, DEVBOX),
                step("Sign-in risk", signin::risk, LOCAL),
                step("Sign-in done", signin::done, LOCAL),
                step("Nothing stored", signin::nothing_stored, LOCAL),
                step("Sign-in error", signin::error, LOCAL),
                step("ChatGPT account", signin::account, LOCAL),
                step("Another provider", signin::another_provider, LOCAL),
            ],
        ),
        Scene::new(
            "Setup: custom endpoint",
            vec![
                step("Endpoint", custom::form, LOCAL),
                step("Auth", custom::auth, LOCAL),
                step("Models", custom::models, LOCAL),
                step("Models failed", custom::listing_failed, LOCAL),
                step("Limits", custom::limits, LOCAL),
                step("Costs", custom::costs, LOCAL),
                step("Field", custom::field_text, LOCAL),
            ],
        ),
        // Web search, from /web and from the agent.
        Scene::new(
            "Setup: web search",
            vec![
                step("Web search", web::picker, LOCAL),
                step("For the agent", web::agent_request, LOCAL),
                step("Approve", web::approve, LOCAL),
                step("Done", web::done, LOCAL),
                step("Key", login::paste, LOCAL),
            ],
        ),
        // Models, and the theme picker (no scrim, so the preview is true).
        Scene::new(
            "Setup: models and theme",
            vec![
                step("Model roles", models::roles, LOCAL),
                step("Model role", models::edit, LOCAL),
                step("Role model", models::model, LOCAL),
                step("Model sets", models::sets, LOCAL),
                Tab::single("Theme", View::Session(LOCAL)).with_overlay(themes::picker, LOCAL, Place::CentreClear),
            ],
        ),
        // MCP servers, on the devbox.
        Scene::new(
            "Setup: MCP servers",
            vec![
                step("MCP servers", mcp::list_servers, DEVBOX),
                step("Server actions", mcp::actions, DEVBOX),
                step("Source", mcp::source, DEVBOX),
                step("Presets", mcp::presets, DEVBOX),
                step("Parameter", mcp::parameter, DEVBOX),
                step("Command line", mcp::command_line, DEVBOX),
                step("URL", mcp::url, DEVBOX),
                step("Headers", mcp::headers, DEVBOX),
                step("Environment", mcp::environment, DEVBOX),
                step("Save to", mcp::save_to, DEVBOX),
                step("Name", mcp::name, DEVBOX),
                step("Summary", mcp::summary, DEVBOX),
                step("Import", mcp::import, DEVBOX),
            ],
        ),
        // Memory: the picker, history, a diff, the editor in a tile, and the external editor's wait.
        Scene::new(
            "Setup: memory",
            vec![
                step("Memory", memory::picker, LOCAL),
                step("History", memory::history, LOCAL),
                step("Diff", memory::commit_diff, LOCAL),
                Tab::pair("Editor", View::custom(memory::editor, LOCAL), View::Session(LOCAL)),
                Tab::pair("External editor", View::custom(memory::editor, LOCAL), View::Session(LOCAL)).with_overlay(
                    memory::external,
                    LOCAL,
                    Place::Centre,
                ),
            ],
        ),
        // The state key at attach and its set-up offer; the startup offers, once per app start per host.
        Scene::new(
            "Setup: state key and offers",
            vec![
                step("Passphrase", state::passphrase, DEVBOX),
                step("Passphrase retry", state::retry, DEVBOX),
                step("Passphrase refused", state::refused, DEVBOX),
                step("State key offer", state::offer, DEVBOX),
                step("Import offer", offers::import, LOCAL),
                step("Trust offer", offers::trust, DEVBOX),
            ],
        ),
    ]
}

pub fn sessions() -> Vec<Session> {
    vec![
        data::session(LOCAL, "Desktop app design", "local", "gui-design", AgentState::Idle),
        data::session(DEVBOX, "Fix flaky attach test", "devbox", "fix/attach", AgentState::Idle),
    ]
}
