//! What every front end needs before its agent exists: config, context, plugins and providers.

use mu_base::{config, secrets};
use mu_common::paths;
use mu_provider::provider::client::Providers;
use mu_tools::{context, plugin, tools};
use std::rc::Rc;

/// Everything a session needs that depends only on the working directory.
pub struct Setup {
    pub cfgs: Rc<config::Configs>,
    pub ctx: Rc<context::Context>,
    pub host: Rc<plugin::host::PluginHost>,
    pub providers: Rc<Providers>,
    pub notice_tx: tokio::sync::mpsc::UnboundedSender<String>,
    pub notice_rx: tokio::sync::mpsc::UnboundedReceiver<String>,
}

/// Prints notices to stderr until told to stop, then prints whatever is still queued.
pub fn spawn_notice_printer(
    mut rx: tokio::sync::mpsc::UnboundedReceiver<String>,
) -> (tokio::sync::oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let (done, mut done_rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::task::spawn_local(async move {
        loop {
            tokio::select! {
                n = rx.recv() => match n {
                    Some(n) => eprintln!("{n}"),
                    None => break,
                },
                _ = &mut done_rx => {
                    while let Ok(n) = rx.try_recv() {
                        eprintln!("{n}");
                    }
                    break;
                }
            }
        }
    });
    (done, handle)
}

/// What `setup` reads from disk: plain data, so it can be loaded on a blocking thread (a deep
/// tree makes the context scan take tens of milliseconds) and turned into a `Setup` on the caller's.
pub struct Loaded {
    cfgs: config::Configs,
    ctx: context::Context,
    manifests: Vec<plugin::manifest::Manifest>,
    servers: Vec<mu_tools::mcp::config::McpServer>,
    mcp_scope: Option<Vec<String>>,
    warnings: Vec<String>,
}

impl Loaded {
    pub fn configs(&self) -> &config::Configs {
        &self.cfgs
    }

    pub fn context(&self) -> &context::Context {
        &self.ctx
    }

    /// Limits the session to these MCP servers (`PluginHost::set_mcp_scope`); `None` is all.
    pub fn set_mcp_scope(&mut self, scope: Option<Vec<String>>) {
        self.mcp_scope = scope;
    }

    pub fn context_mut(&mut self) -> &mut context::Context {
        &mut self.ctx
    }

    /// Merges additional per-session MCP servers (such as ACP `mcpServers`) into the loaded list.
    /// A server with the same name as a configured one replaces it.
    pub fn merge_mcp_servers(&mut self, extra: Vec<mu_tools::mcp::config::McpServer>) {
        for s in extra {
            if let Some(slot) = self.servers.iter_mut().find(|e| e.name == s.name) {
                *slot = s;
            } else {
                self.servers.push(s);
            }
        }
    }
}

pub fn load(cwd: &std::path::Path) -> Loaded {
    let cfgs = config::Configs::load();
    let ctx = context::Context::load_for(cwd, &cfgs);
    let (manifests, mut warnings) = plugin::manifest::discover(&paths::mu_home().join("plugins"));
    let (servers, mcp_warnings) = mu_tools::mcp::config::load(cwd, &paths::profile_home());
    warnings.extend(mcp_warnings);
    Loaded { cfgs, ctx, manifests, servers, mcp_scope: None, warnings }
}

pub fn setup(cwd: &std::path::Path) -> Setup {
    build(cwd, load(cwd))
}

pub fn build(cwd: &std::path::Path, loaded: Loaded) -> Setup {
    let Loaded { cfgs, ctx, manifests, servers, mcp_scope, mut warnings } = loaded;
    let (cfgs, ctx) = (Rc::new(cfgs), Rc::new(ctx));
    let (notice_tx, notice_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    for r in [secrets::configure(cfgs.mu.secrets.env.clone()), tools::edit::set_mode(&cfgs.mu.edit.mode)] {
        if let Err(e) = r {
            let _ = notice_tx.send(format!("warning: {e}"));
        }
    }
    for w in cfgs.warnings.iter().chain(&ctx.warnings) {
        let _ = notice_tx.send(format!("warning: {w}"));
    }
    let mcp_lifetime = match plugin::manifest::Lifetime::parse(&cfgs.mu.mcp.lifetime) {
        Some(l) => l,
        None => {
            if !cfgs.mu.mcp.lifetime.is_empty() {
                warnings.push(format!("[mcp] lifetime `{}` is not valid; using session", cfgs.mu.mcp.lifetime));
            }
            plugin::manifest::Lifetime::Session
        }
    };
    let host = plugin::host::PluginHost::new_with_mcp(
        manifests,
        servers,
        mcp_lifetime,
        mu_tools::mcp::cache::dir(),
        warnings,
        notice_tx.clone(),
        plugin::host::InitParams { cwd: cwd.to_string_lossy().into(), ..Default::default() },
        tools::is_builtin,
    );
    host.set_gateway_plugin(cfgs.mu.gateway.plugin.clone());
    host.set_mcp_scope(mcp_scope);
    let providers = Rc::new(Providers::new(
        cfgs.clone(),
        mu_provider::provider::endpoint::GatewaySource::new(host.gateway_start())
            .with_plugin(host.gateway_peek(), host.gateway_prices()),
    ));
    // A malformed providers.toml is reported here; model resolution fails on it until it is fixed.
    if let Err(e) = providers.custom_registry().snapshot() {
        let _ = notice_tx.send(format!("warning: {e:#}"));
    }
    host.set_providers(&providers);
    Setup { cfgs, ctx, host, providers, notice_tx, notice_rx }
}
