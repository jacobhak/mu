//! Scenes of the setup flows (`mu-gui --shots`): each sketched state of gui-wireframes 7c as the floating panel draws
//! it over the window (`views::setup`), with the sketch's sample data. The Theme picker opens with no scrim, so its
//! preview is true; the memory editor is a tile's content.
use super::{Build, Scene};
use crate::theme::Theme;
use crate::views::ViewCtx;
use crate::views::floating;
use crate::views::setup::login;
use crate::views::setup::{
    Common, Control, FormRow, Group, List, Panel, Row, custom, mcp, memory, models, offers, signin, state, themes, web,
};
use gpui::prelude::*;
use gpui::{AnyElement, App, div};

const AREA: &str = "Setup";

fn s(name: &'static str, light: bool, build: Build) -> Scene {
    Scene { area: AREA, name, width: 960.0, height: 720.0, light, build }
}

pub fn scenes() -> Vec<Scene> {
    vec![
        // 7c: the login picker, the key flow's steps, and logging out.
        s("setup: log in", true, |t, _, _| panel(t, login::sample::picker_panel())),
        s("setup: log in rejected", false, |t, _, _| panel(t, login::sample::rejected())),
        s("setup: API key menu", false, |t, _, _| panel(t, login::sample::menu_panel())),
        s("setup: API key choose", false, |t, _, _| panel(t, login::sample::choose_panel())),
        s("setup: API key paste", false, |t, _, _| panel(t, login::sample::paste_panel())),
        s("setup: API key command", false, |t, _, _| panel(t, login::sample::command_panel())),
        s("setup: API key checking", false, |t, _, _| panel(t, login::sample::checking_panel())),
        s("setup: API key no answer", false, |t, _, _| panel(t, login::sample::no_answer_panel())),
        s("setup: API key chat use", false, |t, _, _| panel(t, login::sample::chat_use_panel())),
        s("setup: log out", false, |t, _, _| panel(t, login::sample::logout_panel())),
        // The sign-in screen: ChatGPT, MCP OAuth, gateway sign-in.
        s("setup: sign-in link", true, |t, _, _| panel(t, signin::sample::link_step())),
        s("setup: MCP login", false, |t, _, _| panel(t, signin::sample::mcp_link())),
        s("setup: sign-in risk", false, |t, _, _| panel(t, signin::sample::risk_panel())),
        s("setup: sign-in done", false, |t, _, _| panel(t, signin::sample::done_panel())),
        s("setup: nothing stored", false, |t, _, _| panel(t, signin::sample::nothing_stored_panel())),
        s("setup: sign-in error", false, |t, _, _| panel(t, signin::sample::error_panel())),
        s("setup: ChatGPT account", false, |t, _, _| panel(t, signin::sample::account_panel())),
        s("setup: another provider", false, |t, _, _| panel(t, signin::sample::another_provider_panel())),
        // The custom endpoint's panel: its screens as the flow's views.
        s("setup: custom endpoint", false, |t, _, _| panel(t, custom_form())),
        s("setup: custom auth", false, |t, _, _| panel(t, custom_auth())),
        s("setup: custom models", false, |t, _, _| panel(t, custom_models())),
        s("setup: custom models failed", false, |t, _, _| panel(t, custom_failed())),
        s("setup: custom limits", false, |t, _, _| panel(t, custom_limits())),
        s("setup: custom costs", false, |t, _, _| panel(t, custom_costs())),
        s("setup: custom field", false, |t, _, _| panel(t, custom_field())),
        // Web search, from /web and from the agent.
        s("setup: web search", false, |t, _, _| panel(t, web::sample::picker_panel())),
        s("setup: web search for the agent", false, |t, _, _| panel(t, web::sample::agent_request_panel())),
        s("setup: web search approve", false, |t, _, _| panel(t, web::sample::approve_panel())),
        s("setup: web search done", false, |t, _, _| panel(t, web::sample::done_panel())),
        s("setup: web search key", false, |t, _, _| panel(t, login::sample::paste_panel())),
        // Models, and the theme picker (no scrim, so the preview is true).
        s("setup: model roles", false, |t, _, _| panel(t, models_roles())),
        s("setup: model role", false, |t, _, _| panel(t, models_edit())),
        s("setup: role model", false, |t, _, _| panel(t, models_model())),
        s("setup: model sets", false, |t, _, _| panel(t, models_sets())),
        s("setup: theme", true, |t, _, _| unscrimmed(t, themes::picker(themes_rows(), 0))),
        // MCP servers: the wizard's steps and the import.
        s("setup: MCP servers", false, |t, _, _| panel(t, mcp_servers())),
        s("setup: MCP source", false, |t, _, _| panel(t, mcp_source())),
        s("setup: MCP presets", false, |t, _, _| panel(t, mcp_presets())),
        s("setup: MCP parameter", false, |t, _, _| {
            panel(t, mcp_text("Popular servers: filesystem", "Directory the server can read", "~/code/private"))
        }),
        s("setup: MCP command line", false, |t, _, _| {
            panel(t, mcp_text("Add an MCP server", "Command line", "npx -y @modelcontextprotocol/server-filesystem ."))
        }),
        s("setup: MCP URL", false, |t, _, _| {
            panel(t, mcp_text("Add an MCP server", "Server url", "https://mcp.linear.app/mcp"))
        }),
        s("setup: MCP headers", false, |t, _, _| {
            panel(
                t,
                mcp_text(
                    "Add an MCP server",
                    "Headers as quoted words (optional)",
                    "\"Authorization: Bearer ${LINEAR_TOKEN}\"",
                ),
            )
        }),
        s("setup: MCP environment", false, |t, _, _| {
            panel(
                t,
                mcp_text(
                    "Add an MCP server",
                    "Environment as K=V K2=V2 (optional; ${VAR} references work)",
                    "GITHUB_TOKEN=ghp_9xQ4Lr ${GITHUB_HOST}",
                ),
            )
        }),
        s("setup: MCP save to", false, |t, _, _| panel(t, mcp_save_to())),
        s("setup: MCP name", false, |t, _, _| {
            panel(t, mcp_text("Add an MCP server", "Server name (letters, digits, _ and -)", "github"))
        }),
        s("setup: MCP summary", false, |t, _, _| panel(t, mcp_summary())),
        s("setup: MCP import", false, |t, _, _| panel(t, mcp_import())),
        // Memory: the picker, history, a diff, the editor in a tile, and the external editor's wait.
        s("setup: memory", false, |t, _, _| panel(t, memory_picker())),
        s("setup: memory history", false, |t, _, _| panel(t, memory_history())),
        s("setup: memory diff", false, |t, _, _| panel(t, memory_diff())),
        s("setup: memory editor", false, |t, _, cx| memory_editor(t, cx)),
        s("setup: memory external editor", false, |t, _, cx| memory_external(t, cx)),
        // The state key at attach and its set-up offer; the startup offers, once per app start per host.
        s("setup: passphrase", false, |t, _, _| panel(t, state::passphrase(None, Some("devbox".into())))),
        s("setup: passphrase retry", false, |t, _, _| panel(t, state::retry(2, Some("devbox".into())))),
        s("setup: passphrase refused", false, |t, _, _| panel(t, state::refused(Some("devbox".into())))),
        s("setup: state key offer", false, |t, _, _| {
            panel(t, state::offer("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIK3vQ8wZ mu@laptop", Some("devbox".into())))
        }),
        s("setup: import offer", false, |t, _, _| panel(t, offers_import())),
        s("setup: trust offer", false, |t, _, _| panel(t, offers_trust())),
    ]
}

/// The panel over the window, under its scrim.
fn panel(t: &Theme, p: Panel) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false };
    let body = div().size_full().bg(t.chrome);
    div()
        .size_full()
        .relative()
        .child(body)
        .child(floating::layer(t, crate::views::setup::view(&c, &p)))
        .into_any_element()
}

/// The panel with no scrim over the window: the theme picker's preview stays true.
fn unscrimmed(t: &Theme, p: Panel) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false };
    div()
        .size_full()
        .relative()
        .bg(t.chrome)
        .child(
            div().absolute().inset_0().flex().justify_center().items_center().child(crate::views::setup::view(&c, &p)),
        )
        .into_any_element()
}

fn row(label: &str, detail: &str, check: bool) -> Row {
    login::row(label, detail, check)
}

fn list(title: &str, rows: Vec<Row>, selected: usize, hints: Vec<(&'static str, &'static str)>) -> Panel {
    Panel::List(List {
        common: Common { title: title.into(), ..Common::default() },
        rows,
        selected,
        blocks: Vec::new(),
        hints,
    })
}

fn custom_form() -> Panel {
    let field = |label: &str, value: &str| (label.to_string(), value.to_string());
    custom::form(
        "Add a custom endpoint",
        "Chat Completions, at <base URL>/chat/completions; never through omp.\nWrites ~/.mu/providers.toml, and ~/.mu/auth.json for a key chosen here.",
        vec![
            field("Provider id", "lab"),
            field("Label", "Lab"),
            field("Base URL", "https://lab.example.com/v1"),
            field("Key", "Paste a key"),
            field("Models", "2 models"),
        ],
        0,
        None,
    )
}

fn custom_auth() -> Panel {
    custom::list(
        "How does the endpoint take its key?",
        "Stored in ~/.mu/auth.json under this id, never in ~/.mu/providers.toml.",
        vec![
            row("Paste a key (current)", "typed now, shown as bullets; the composer takes it", false),
            row("Use an environment variable", "$LAB_API_KEY is not set", false),
            row("Use a command", "a command that prints the key, run through sh", false),
            row("No authentication", "requests carry no key, and nothing is stored", false),
        ],
        0,
        true,
        None,
    )
}

fn custom_models() -> Panel {
    custom::list(
        "Choose a model for Lab",
        "Listed by https://lab.example.com/v1/models: 3 models.",
        vec![
            row("llama-4-70b", "128k context", true),
            row("qwen-3-32b", "32k context", true),
            row("mistral-large", "128k context", false),
            row("Type a model id…", "one the listing does not show", false),
            row("Ask the endpoint again", "read https://lab.example.com/v1/models now", false),
        ],
        0,
        true,
        None,
    )
}

fn custom_failed() -> Panel {
    custom::listing_failed(
        "Choose a model for Lab",
        "https://lab.example.com/v1/models",
        vec![
            row("Type a model id…", "one the listing does not show", false),
            row("Ask the endpoint again", "read https://lab.example.com/v1/models now", false),
        ],
        None,
    )
}

fn custom_limits() -> Panel {
    custom::list(
        "Limits and reasoning",
        "Context window 128,000 tokens · output limit 8,192 tokens",
        vec![
            row("Reasoning", "Effort levels", false),
            row("low", "off", false),
            row("medium", "on", false),
            row("high", "on", false),
        ],
        0,
        true,
        None,
    )
}

fn custom_costs() -> Panel {
    custom::list(
        "Costs",
        "Dollars per million tokens. Empty leaves the model unpriced.",
        vec![
            row("Input", "1.10", false),
            row("Output", "4.40", false),
            row("Cache read", "0.11", false),
            row("Cache write", "1.38", false),
        ],
        0,
        true,
        None,
    )
}

fn custom_field() -> Panel {
    custom::text("Edit custom endpoint: Lab", "Base URL", "https://lab.example.com/v1", false, None)
}

fn models_roles() -> Panel {
    models::roles(
        "main",
        "~/.mu/models.toml",
        vec![
            row("@default", "opus-5 · high", false),
            row("@task", "sonnet-5 · medium", false),
            row("@scout", "haiku-5 · off", false),
            row("@review", "opus-5 · high · fallback @default", false),
            row("New role…", "", false),
        ],
        None,
    )
}

fn models_model() -> Panel {
    models::model(
        "@task",
        vec![
            row("sonnet-5", "200k context · reasoning", true),
            row("opus-5", "1M context · reasoning", false),
            row("haiku-5", "200k context", false),
        ],
        0,
        "Listed by the providers you have keys for.",
        None,
    )
}

fn models_sets() -> Panel {
    models::sets(
        vec![
            row("main", "@default: opus-5 · active", true),
            row("review", "@default: sonnet-5", false),
            row("cheap", "@default: haiku-5", false),
            row("New set…", "", false),
        ],
        None,
    )
}

fn models_edit() -> Panel {
    let value = |label: &str, text: &str, chevron: bool| FormRow {
        label: label.into(),
        control: Control::Value { text: text.into(), chevron },
    };
    let popup = |label: &str, text: &str| FormRow { label: label.into(), control: Control::Popup(text.into()) };
    models::edit(
        "@review",
        vec![
            Group { title: None, rows: vec![popup("Model", "opus-5"), popup("Thinking", "high")] },
            Group {
                title: Some("Custom role"),
                rows: vec![
                    value("Fallbacks", "@default then @scout", true),
                    value("Description", "Reviews a diff before a merge", true),
                    FormRow { label: "Delegate".into(), control: Control::Switch(true) },
                ],
            },
            Group {
                title: None,
                rows: vec![
                    value("Clear assignment", "Save restores @default", false),
                    value("Delete role…", "from set main", false),
                ],
            },
        ],
        0,
        None,
        None,
    )
}

fn themes_rows() -> Vec<Row> {
    vec![
        row("catppuccin", "dark · bundled · current", true),
        row("tokyo-night", "dark · bundled", false),
        row("catppuccin-latte", "light · bundled", false),
        row("flexoki-light", "light · bundled", false),
        row("solarized-dark", "dark · ~/.mu/themes", false),
    ]
}

fn mcp_servers() -> Panel {
    mcp::pick(
        "MCP servers",
        vec![
            row("github", "command · user · connected", false),
            row("filesystem", "command · project · off", false),
            row("linear", "http · user · needs login", false),
            row("Add a server…", "guided: discovered, popular or custom", false),
            row("Import from other tools…", "2 found: Claude Code, Cursor", false),
        ],
        Some("devbox".into()),
    )
}

fn mcp_source() -> Panel {
    mcp::pick(
        "Add an MCP server",
        vec![
            row("Discovered on this machine (2)", "Claude Code, Cursor", false),
            row("Popular servers", "filesystem, github, fetch", false),
            row("Custom command", "a command line and its environment", false),
            row("Custom URL", "a url and its headers", false),
        ],
        Some("devbox".into()),
    )
}

fn mcp_presets() -> Panel {
    mcp::pick(
        "Popular servers",
        vec![
            row("filesystem", "files in a directory you choose", false),
            row("github", "issues, pull requests, repositories", false),
            row("fetch", "pages from the web", false),
            row("postgres", "read-only queries", false),
        ],
        Some("devbox".into()),
    )
}

fn mcp_text(title: &str, prompt: &str, typed: &str) -> Panel {
    mcp::text(title, prompt, typed, "", Some("devbox".into()))
}

fn mcp_save_to() -> Panel {
    mcp::pick(
        "Save to",
        vec![row("User", "all your projects", false), row("Project", "this directory only (.omp/mcp.json)", false)],
        Some("devbox".into()),
    )
}

fn mcp_summary() -> Panel {
    mcp::summary(
        vec![
            ("Name", "github".into()),
            ("Command", "npx -y @modelcontextprotocol/server-github".into()),
            ("Environment", "GITHUB_TOKEN=•••".into()),
            ("Save to", "User (all your projects)".into()),
        ],
        Some("devbox".into()),
    )
}

fn mcp_import() -> Panel {
    mcp::pick(
        "Import a server",
        vec![
            row("github", "Claude Code · user", false),
            row("filesystem", "Cursor · project", false),
            row("postgres", "VS Code · user", false),
        ],
        Some("devbox".into()),
    )
}

fn memory_picker() -> Panel {
    memory::picker(
        vec![
            row("User memory", "1204/8000", false),
            row("This repository", "3390/8000", false),
            row("gui-design-decisions", "How to work on the mu desktop app design", false),
            row("History", "last 50 commits", false),
        ],
        "review on · 2 queued",
        None,
    )
}

fn memory_history() -> Panel {
    memory::history(
        vec![
            row("a3f9c1e  Record the setup decisions", "2h", false),
            row("77be0d2  Note the model sets", "1d", false),
            row("5c10aa9  Add the scout role", "3d", false),
        ],
        None,
    )
}

/// The commit the sample diff shows: the decisions file, one line changed and one added.
const DIFF: &str = concat!(
    "--- a/gui-design-decisions.md\n",
    "+++ b/gui-design-decisions.md\n",
    "@@ -1,4 +1,5 @@\n",
    " # Setup decisions\n",
    " \n",
    "-Log in: the picker opens a dialog.\n",
    "+Log in: the picker opens a floating panel over the layout.\n",
    "+Settings: a second window, Cmd+,.\n",
    " Forms are grouped forms.\n",
);

fn memory_diff() -> Panel {
    memory::commit(
        "a3f9c1e Record the setup decisions",
        "1 file changed, 2 insertions, 1 deletion",
        "gui-design-decisions.md",
        DIFF,
        None,
    )
}

fn memory_editor(t: &Theme, cx: &mut App) -> AnyElement {
    let _ = cx;
    let c = ViewCtx { t, focused: true, dimmed: false };
    div().size_full().bg(t.chrome).child(memory::editor(&c)).into_any_element()
}

fn memory_external(t: &Theme, cx: &mut App) -> AnyElement {
    let _ = cx;
    let c = ViewCtx { t, focused: true, dimmed: false };
    div().size_full().relative().bg(t.chrome).child(floating::layer(t, memory::external(&c))).into_any_element()
}

fn offers_import() -> Panel {
    offers::import(
        vec![
            vec!["Found in omp:".into(), "  @default = opus-5 · high".into(), "  @task = sonnet-5 · medium".into()],
            vec!["Found in pi:".into(), "  @default = opus-5".into()],
        ],
        vec![
            row("Import from omp", "copy it into models.toml", false),
            row("Import from pi", "copy what is listed above", false),
            row("Not now", "ask again next start; /modelset import copies it later", false),
        ],
        Some("devbox".into()),
    )
}

fn offers_trust() -> Panel {
    offers::trust(
        vec![vec![".omp/mcp.json".into(), "  filesystem: npx -y @modelcontextprotocol/server-filesystem .".into()]],
        vec![
            row("Trust", "start them; asked again if the file's servers change", false),
            row("Not now", "they stay off; /mcp trust starts them later", false),
        ],
        Some("devbox".into()),
    )
}
