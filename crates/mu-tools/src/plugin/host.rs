//! The plugin host: the registry of native plugins and MCP servers, tool listing and dispatch, hooks.

use super::manifest::{self, Lifetime, Manifest};
use super::process::Proc;
use crate::mcp;
use crate::permissions::Access;
use crate::tools::relay::{RelayAllow, RelaySpend};
use mu_base::tool::{ToolDef, ToolOutput};
use mu_provider::provider::client::Providers;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Default)]
pub struct InitParams {
    pub cwd: String,
    pub session_id: String,
    pub session_file: Option<String>,
    /// A subagent's session: plugins that learn from conversations skip it.
    pub subagent: bool,
}

/// State shared with every plugin process's reader task.
pub(super) struct Shared {
    pub(super) providers: RefCell<Weak<Providers>>,
    pub(super) notices: mpsc::UnboundedSender<String>,
    pub(super) init: RefCell<InitParams>,
    /// `[gateway] plugin`: the plugin that is the gateway; none means the first one with `provider = "gateway"`.
    pub(super) gateway_plugin: RefCell<Option<String>>,
    pub(super) cache_dir: std::path::PathBuf,
    /// A terminal UI is attached, so `/mcp login <name>` can be offered.
    pub(super) interactive: Cell<bool>,
}

/// Whether the backend a gateway plugin runs is installed: `mu-gateway` runs omp, or the program `--backend` names,
/// from `$MU_HOME/bin`. Any other plugin has no backend of mu's to check.
fn backend_installed(m: &Manifest, home: &std::path::Path) -> bool {
    let runs_gateway =
        m.command.first().and_then(|c| std::path::Path::new(c).file_name()).is_some_and(|n| n == "mu-gateway");
    if !runs_gateway {
        return true;
    }
    let backend = m.command.iter().position(|a| a == "--backend").and_then(|i| m.command.get(i + 1));
    match backend.map_or("omp", String::as_str) {
        b @ ("omp" | "pi") => std::fs::symlink_metadata(home.join("bin").join(b)).is_ok(),
        _ => true,
    }
}

/// What a slot runs: a native plugin from its manifest, or an MCP server with its own state.
pub(super) enum Kind {
    Native { manifest: Manifest },
    Mcp(Box<mcp::McpSlot>),
}

pub(super) struct Slot {
    /// Hooks for this plugin are skipped until then (it timed out on one).
    pub(super) skip_hooks_until: Cell<Option<Instant>>,
    pub(super) kind: Kind,
    pub(super) proc: RefCell<Option<Rc<Proc>>>,
    pub(super) start: tokio::sync::Mutex<()>,
}

impl Slot {
    /// `<plugin>`, or `mcp:<server>` for an MCP server.
    pub(super) fn name(&self) -> String {
        match &self.kind {
            Kind::Native { manifest } => manifest.name.clone(),
            Kind::Mcp(m) => format!("mcp:{}", m.name()),
        }
    }

    /// What is started: the manifest's first command word, or the MCP server's name.
    pub(super) fn program(&self) -> String {
        match &self.kind {
            Kind::Native { manifest } => manifest.command[0].clone(),
            Kind::Mcp(m) => m.name(),
        }
    }

    pub(super) fn native(&self) -> Option<&Manifest> {
        match &self.kind {
            Kind::Native { manifest } => Some(manifest),
            Kind::Mcp(_) => None,
        }
    }

    pub(super) fn as_mcp(&self) -> Option<&mcp::McpSlot> {
        match &self.kind {
            Kind::Mcp(m) => Some(m),
            Kind::Native { .. } => None,
        }
    }

    /// Hook subscriptions; an MCP server has none.
    pub(super) fn hooks(&self) -> &[String] {
        match &self.kind {
            Kind::Native { manifest } => &manifest.hooks,
            Kind::Mcp(_) => &[],
        }
    }

    pub(super) fn requires(&self, sub: &str) -> bool {
        match &self.kind {
            Kind::Native { manifest } => manifest.required_hooks.iter().any(|h| h == sub),
            Kind::Mcp(_) => false,
        }
    }

    /// Forgets `proc` as this slot's process, so the next call starts a fresh one.
    pub(super) fn detach(&self, proc: &Rc<Proc>) {
        let mut cur = self.proc.borrow_mut();
        if cur.as_ref().is_some_and(|c| Rc::ptr_eq(c, proc)) {
            *cur = None;
        }
    }
}

/// Forgets `proc` as `slot`'s process and shuts it down. Detaching first means a call that arrives
/// during the shutdown starts a fresh process.
pub(super) async fn stop_slot(slot: &Slot, proc: &Rc<Proc>) {
    slot.detach(proc);
    proc.shutdown().await;
}

/// What `PluginHost::mcp_sync` changed, by server name.
#[derive(Debug, Default, PartialEq)]
pub struct McpSync {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

impl McpSync {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// The runtime state of one MCP server.
#[derive(Debug, Clone, Default)]
pub struct McpInfo {
    pub running: bool,
    /// The tool list is known this session.
    pub listed: bool,
    pub failed: bool,
    pub needs_login: bool,
    pub tools: Vec<String>,
}

/// A provider the gateway plugin signs in to. Without an `id`, the plugin's own tool asks which.
#[derive(Debug, Clone, PartialEq)]
pub struct GatewayLogin {
    pub id: Option<String>,
    pub label: String,
}

/// The program that signs in, which the caller runs on the user's terminal with `env` added.
#[derive(Debug, Clone, PartialEq)]
pub struct GatewayLoginCommand {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// A plugin written before an optional method existed answers it with a JSON-RPC "method not found".
fn is_method_not_found(e: &str) -> bool {
    e.starts_with("method not found")
}

pub struct PluginHost {
    pub(super) slots: RefCell<Vec<Rc<Slot>>>,
    pub(super) shared: Rc<Shared>,
    pub warnings: Vec<String>,
    /// Every advertised MCP tool name, so a later listing can tell a clash.
    pub(super) seen: RefCell<std::collections::HashSet<String>>,
    /// The lifetime of an MCP server added after startup.
    pub(super) mcp_lifetime: Cell<Lifetime>,
    /// Built-in tool names: a plugin or MCP tool may not take one.
    pub(super) reserved: fn(&str) -> bool,
    /// Tools a relayed process offers whose plugin is on its parent: calls go over the relay.
    relay_tools: RefCell<Vec<(ToolDef, Access)>>,
    /// The models a relayed process was allowed to use; it passes them on to its own children.
    relay_allow: RefCell<Option<RelayAllow>>,
    /// What the relayed workers of this process have spent, for `--max-cost`.
    relay_spend: Rc<RelaySpend>,
}

impl PluginHost {
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(
        manifests: Vec<Manifest>,
        warnings: Vec<String>,
        notices: mpsc::UnboundedSender<String>,
        init: InitParams,
    ) -> Rc<Self> {
        Self::new_with_mcp(
            manifests,
            Vec::new(),
            Lifetime::Session,
            mcp::cache::dir(),
            warnings,
            notices,
            init,
            crate::tools::is_builtin,
        )
    }

    /// Native manifests, then MCP servers (each a plugin that only provides tools, advertised
    /// from the cache in `cache_dir` when it has them).
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_mcp(
        manifests: Vec<Manifest>,
        servers: Vec<mcp::config::McpServer>,
        mcp_lifetime: Lifetime,
        cache_dir: std::path::PathBuf,
        warnings: Vec<String>,
        notices: mpsc::UnboundedSender<String>,
        init: InitParams,
        reserved: fn(&str) -> bool,
    ) -> Rc<Self> {
        let mut warnings = warnings;
        let mut seen = std::collections::HashSet::new();
        let mut slots: Vec<Rc<Slot>> = manifests
            .into_iter()
            .map(|mut m| {
                m.tools.retain(|t| {
                    let clash = reserved(&t.name) || !seen.insert(t.name.clone());
                    if clash {
                        warnings.push(format!("plugin {}: tool `{}` skipped (name collision)", m.name, t.name));
                    }
                    !clash
                });
                Rc::new(Slot {
                    skip_hooks_until: Cell::new(None),
                    kind: Kind::Native { manifest: m },
                    proc: RefCell::new(None),
                    start: tokio::sync::Mutex::new(()),
                })
            })
            .collect();
        for s in servers {
            slots.push(Self::mcp_slot(s, &init.cwd, &cache_dir, &mut seen, &mut warnings, reserved));
        }
        let shared = Rc::new(Shared {
            providers: RefCell::new(Weak::new()),
            notices,
            init: RefCell::new(init),
            gateway_plugin: RefCell::new(None),
            cache_dir,
            interactive: Cell::new(false),
        });
        Rc::new(Self {
            slots: RefCell::new(slots),
            shared,
            warnings,
            seen: RefCell::new(seen),
            mcp_lifetime: Cell::new(mcp_lifetime),
            reserved,
            relay_tools: RefCell::new(Vec::new()),
            relay_allow: RefCell::new(None),
            relay_spend: Rc::default(),
        })
    }

    /// Names the plugin that serves as the gateway (`[gateway] plugin`); `None` is the default pick.
    pub fn set_gateway_plugin(&self, name: Option<String>) {
        *self.shared.gateway_plugin.borrow_mut() = name.filter(|n| !n.is_empty());
    }

    /// Updates the lifetime used for MCP server processes (`[mcp] lifetime`).
    pub fn set_mcp_lifetime(&self, lifetime: Lifetime) {
        self.mcp_lifetime.set(lifetime);
    }

    /// Takes the `relayModels` of a task payload; absent or unparsable means none.
    pub fn set_relay_allow(&self, v: Option<&Value>) {
        *self.relay_allow.borrow_mut() = v.and_then(|v| serde_json::from_value(v.clone()).ok());
    }

    pub fn relay_allow(&self) -> Option<RelayAllow> {
        self.relay_allow.borrow().clone()
    }

    pub fn relay_spend(&self) -> Rc<RelaySpend> {
        self.relay_spend.clone()
    }

    pub fn set_providers(&self, p: &Rc<Providers>) {
        *self.shared.providers.borrow_mut() = Rc::downgrade(p);
    }

    pub fn providers(&self) -> Option<Rc<Providers>> {
        self.shared.providers.borrow().upgrade()
    }

    /// Takes the `relayTools` of a task payload (`null` or absent: none). An entry that does not
    /// parse is skipped.
    pub fn set_relay_tools(&self, list: Option<&Value>) {
        let tools = list
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let def = ToolDef {
                    name: t.get("name")?.as_str()?.to_string(),
                    description: t.get("description")?.as_str()?.to_string(),
                    schema: t.get("parameters")?.clone(),
                };
                Some((def, Access::parse(t.get("access")?.as_str()?)?))
            })
            .collect();
        *self.relay_tools.borrow_mut() = tools;
    }

    /// The relayed tools this process has no plugin for.
    pub fn relay_tool_defs(&self) -> Vec<ToolDef> {
        let tools = self.relay_tools.borrow();
        tools.iter().filter(|(d, _)| !self.has_tool(&d.name)).map(|(d, _)| d.clone()).collect()
    }

    pub(crate) fn relay_tool_access(&self, name: &str) -> Option<Access> {
        if self.has_tool(name) {
            return None;
        }
        self.relay_tools.borrow().iter().find(|(d, _)| d.name == name).map(|(_, a)| *a)
    }

    /// The `relayTools` of a child's task payload: this process's own `web_search` when its web
    /// search is ready, else what it was given itself (a relayed process passes them on).
    pub fn relay_tools_payload(&self) -> Vec<Value> {
        let entry = |d: &ToolDef, a: Access| json!({"name": d.name, "description": d.description, "parameters": d.schema, "access": a.as_str()});
        if let Some(access) = self.tool_access("web_search") {
            let ready = self.providers().is_some_and(|p| {
                matches!(mu_provider::auth::web::status(p.store()), mu_provider::auth::web::WebStatus::Ready(_))
            });
            let def = self.tool_defs().into_iter().find(|d| d.name == "web_search");
            return match (ready, def) {
                (true, Some(d)) => vec![entry(&d, access)],
                _ => Vec::new(),
            };
        }
        self.relay_tools.borrow().iter().map(|(d, a)| entry(d, *a)).collect()
    }

    pub fn set_session(&self, init: InitParams) {
        *self.shared.init.borrow_mut() = init;
    }

    /// The lifetime a slot's process follows: the manifest's, or the configured one for MCP servers.
    pub(super) fn lifetime_of(&self, slot: &Slot) -> Lifetime {
        match &slot.kind {
            Kind::Native { manifest } => manifest.lifetime,
            Kind::Mcp(_) => self.mcp_lifetime.get(),
        }
    }

    /// Every tool a slot offers: its manifest's, or an MCP server's listed ones.
    fn specs(slot: &Slot) -> Vec<manifest::ToolSpec> {
        match &slot.kind {
            Kind::Mcp(m) => m.tools.borrow().iter().map(|t| t.spec.clone()).collect(),
            Kind::Native { manifest } => manifest.tools.clone(),
        }
    }

    pub fn tool_defs(&self) -> Vec<ToolDef> {
        self.slots
            .borrow()
            .iter()
            .flat_map(|s| Self::specs(s))
            .filter_map(|t| match t.schema() {
                Ok(schema) => {
                    Some(ToolDef { name: t.name.clone(), description: t.description.clone(), schema: schema.clone() })
                }
                Err(e) => {
                    let _ = self.shared.notices.send(format!("plugin tool `{}` skipped: {e}", t.name));
                    None
                }
            })
            .collect()
    }

    fn slot_for_tool(&self, name: &str) -> Option<Rc<Slot>> {
        self.slots
            .borrow()
            .iter()
            .find(|s| match &s.kind {
                Kind::Mcp(m) => m.tools.borrow().iter().any(|t| t.spec.name == name),
                Kind::Native { manifest } => manifest.tools.iter().any(|t| t.name == name),
            })
            .cloned()
    }

    /// How the gate judges a plugin's tool: its manifest's tier. `None` for an unknown tool; an MCP
    /// server's tools may change things, whatever they claim.
    pub(crate) fn tool_access(&self, name: &str) -> Option<Access> {
        let slot = self.slot_for_tool(name)?;
        match &slot.kind {
            Kind::Mcp(_) => Some(Access::Exec),
            Kind::Native { manifest } => manifest.tools.iter().find(|t| t.name == name).map(|t| t.access),
        }
    }

    pub(crate) fn has_tool(&self, name: &str) -> bool {
        self.slot_for_tool(name).is_some()
    }

    /// The tool belongs to an MCP server (as opposed to a native plugin).
    pub(crate) fn is_mcp_tool(&self, name: &str) -> bool {
        self.slot_for_tool(name).is_some_and(|s| s.as_mcp().is_some())
    }

    /// `(name, description, running, extra)` per plugin; an MCP server is `mcp:<name>` with its kind
    /// and lifetime, and its tool count as `extra`.
    pub fn status(&self) -> Vec<(String, String, bool, String)> {
        self.slots
            .borrow()
            .iter()
            .map(|s| {
                let (label, extra) = match s.as_mcp() {
                    Some(m) => {
                        let login = if m.needs_login.get() { " · needs login" } else { "" };
                        let label =
                            format!("{} · {}{login}", m.server.borrow().kind_label(), self.lifetime_of(s).label());
                        (label, format!("{} tools", m.tools.borrow().len()))
                    }
                    None => (self.lifetime_of(s).label(), String::new()),
                };
                (s.name(), label, s.proc.borrow().is_some(), extra)
            })
            .collect()
    }

    pub(crate) async fn call_tool(&self, name: &str, args: &Value, cancel: &CancellationToken) -> ToolOutput {
        let fail = |e: String| ToolOutput::err(e);
        let Some(slot) = self.slot_for_tool(name) else { return fail(format!("Unknown tool: {name}")) };
        let proc = match self.ensure(&slot).await {
            Ok(p) => p,
            Err(e) => return fail(e),
        };
        if let Some(w) = proc.mcp() {
            w.used.set(true);
        }
        let mcp_call = slot.as_mcp().and_then(|m| {
            let tools = m.tools.borrow();
            let t = tools.iter().find(|t| t.spec.name == name)?;
            let schema = t.spec.schema().clone().unwrap_or_default();
            let server = m.server.borrow();
            Some((
                server.name.clone(),
                t.remote.clone(),
                json!({"name": t.remote, "arguments": mcp::convert::clean_args(args, &schema)}),
                mcp::timeout_for(&server),
            ))
        });
        let res = match &mcp_call {
            Some((_, _, params, timeout)) => proc.request_c("tools/call", params.clone(), *timeout, Some(cancel)).await,
            None => {
                let timeout = match &slot.kind {
                    Kind::Native { manifest } => Some(manifest.timeout),
                    Kind::Mcp(_) => None,
                };
                proc.request_c("tool/call", json!({"name": name, "arguments": args}), timeout, Some(cancel)).await
            }
        };
        if self.lifetime_of(&slot) == Lifetime::Call {
            stop_slot(&slot, &proc).await;
        }
        match (res, mcp_call) {
            (Ok(v), Some((server, remote, _, _))) => {
                let c = mcp::convert::convert_result(&server, &remote, &v);
                ToolOutput {
                    text: c.text,
                    is_error: c.is_error,
                    display: None,
                    details: Some(c.details),
                    meta: None,
                    images: c.images,
                    changes: Vec::new(),
                }
            }
            (Ok(v), None) => ToolOutput {
                text: v["content"].as_str().unwrap_or_default().into(),
                is_error: v["isError"].as_bool().unwrap_or(false),
                display: v["display"].as_str().map(String::from),
                details: None,
                meta: None,
                images: Vec::new(),
                changes: Vec::new(),
            },
            (Err(e), call) => {
                let msg = match slot.as_mcp() {
                    Some(m) if m.needs_login.get() => self.login_msg(&m.name()),
                    _ => e,
                };
                let mut r = fail(msg);
                // omp records the same details for a call that failed before the server answered.
                r.details = call.map(
                    |(server, remote, _, _)| json!({"serverName": server, "mcpToolName": remote, "isError": true}),
                );
                r
            }
        }
    }

    /// One request to a named plugin, starting it if needed.
    pub async fn request(&self, plugin: &str, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let slot = self
            .slots
            .borrow()
            .iter()
            .find(|s| s.name() == plugin)
            .cloned()
            .ok_or_else(|| format!("no plugin {plugin}"))?;
        let proc = self.ensure(&slot).await?;
        proc.request(method, params, Some(timeout)).await
    }

    /// Runs `hook/<event>` on every plugin subscribed to `sub` (`event` or `event:key`), all at
    /// once under one deadline, and returns the answers in name order. Failures become notices.
    /// A plugin that misses the deadline is skipped for 5 minutes, with one notice.
    pub async fn hook(&self, sub: &str, params: Value) -> Vec<(String, Value)> {
        const SKIP_AFTER_TIMEOUT: Duration = Duration::from_secs(300);
        let event = sub.split(':').next().unwrap_or(sub);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(if event == "session_end" { 10 } else { 30 });
        let now = Instant::now();
        let slots: Vec<Rc<Slot>> = self
            .slots
            .borrow()
            .iter()
            .filter(|s| s.hooks().iter().any(|h| h == sub))
            .filter(|s| s.skip_hooks_until.get().is_none_or(|t| now >= t))
            .cloned()
            .collect();
        let method = format!("hook/{event}");
        let futs = slots.iter().map(|slot| {
            let (params, method) = (params.clone(), method.clone());
            async move {
                let run = async {
                    let p = self.ensure(slot).await?;
                    p.request(&method, params, None).await
                };
                tokio::time::timeout_at(deadline, run).await
            }
        });
        let results = futures_util::future::join_all(futs).await;
        let mut out = Vec::new();
        for (slot, r) in slots.into_iter().zip(results) {
            let name = slot.name();
            match r {
                Ok(Ok(v)) => out.push((name.clone(), v)),
                Ok(Err(e)) => {
                    let _ = self.shared.notices.send(format!("plugin {name}: hook {event} failed: {e}"));
                }
                Err(_) => {
                    slot.skip_hooks_until.set(Some(Instant::now() + SKIP_AFTER_TIMEOUT));
                    let _ = self
                        .shared
                        .notices
                        .send(format!("plugin {name}: hook {event} timed out; skipping its hooks for 5 minutes"));
                }
            }
        }
        out
    }

    /// Runs the `tool_call` hooks one at a time in name order, each on the arguments the previous
    /// one returned. `Ok` is the final arguments; `Err` is the reason to block the call: a hook's
    /// own block, or the failure or timeout of a required hook. Other failures are notices, as in
    /// `hook`; a required hook is never skipped after an earlier timeout.
    pub async fn tool_call_hook(&self, name: &str, mut args: Value) -> Result<Value, String> {
        const SKIP_AFTER_TIMEOUT: Duration = Duration::from_secs(300);
        let now = Instant::now();
        let slots: Vec<Rc<Slot>> = self
            .slots
            .borrow()
            .iter()
            .filter(|s| s.hooks().iter().any(|h| h == "tool_call"))
            .filter(|s| s.requires("tool_call") || s.skip_hooks_until.get().is_none_or(|t| now >= t))
            .cloned()
            .collect();
        for slot in slots {
            let plugin = slot.name();
            let params = json!({"name": name, "arguments": args});
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            let run = async {
                let p = self.ensure(&slot).await?;
                p.request("hook/tool_call", params, None).await
            };
            let required = slot.requires("tool_call");
            match tokio::time::timeout_at(deadline, run).await {
                Ok(Ok(v)) => {
                    if let Some(b) = v["block"].as_str() {
                        return Err(format!("Blocked by plugin {plugin}: {b}"));
                    }
                    if v["arguments"].is_object() {
                        args = v["arguments"].clone();
                    }
                }
                Ok(Err(e)) if required => {
                    return Err(format!("Blocked by plugin {plugin}: its required tool_call hook failed: {e}"));
                }
                Ok(Err(e)) => {
                    let _ = self.shared.notices.send(format!("plugin {plugin}: hook tool_call failed: {e}"));
                }
                Err(_) if required => {
                    return Err(format!("Blocked by plugin {plugin}: its required tool_call hook timed out"));
                }
                Err(_) => {
                    slot.skip_hooks_until.set(Some(Instant::now() + SKIP_AFTER_TIMEOUT));
                    let _ = self
                        .shared
                        .notices
                        .send(format!("plugin {plugin}: hook tool_call timed out; skipping its hooks for 5 minutes"));
                }
            }
        }
        Ok(args)
    }

    /// The one gateway plugin: the configured name, else the only loaded plugin with `provider = "gateway"` (so a
    /// single installed gateway keeps working without config). Both gateway plugins ship with mu whether or not their
    /// backend does, so among several candidates only those whose backend is installed under `$MU_HOME/bin` count (a
    /// copy on `PATH` is not a choice). Several of those and no name is an error, never the first one: that would
    /// pick whose credentials and billing a request uses. Every gateway call resolves through here so they cannot
    /// disagree.
    pub(super) fn provider_slot(&self, kind: &str) -> Result<Rc<Slot>, String> {
        let dir = mu_common::paths::mu_home().join("plugins");
        let slots = self.slots.borrow();
        let found = || {
            let found: Vec<String> = slots.iter().filter(|s| s.native().is_some()).map(|s| s.name()).collect();
            if found.is_empty() { "no plugins".to_string() } else { found.join(", ") }
        };
        let configured = self.shared.gateway_plugin.borrow().clone();
        let Some(name) = configured else {
            let candidates: Vec<&Rc<Slot>> =
                slots.iter().filter(|s| s.native().and_then(|m| m.provider.as_deref()) == Some(kind)).collect();
            let ready: Vec<&Rc<Slot>> = candidates
                .iter()
                .copied()
                .filter(|s| s.native().is_none_or(|m| backend_installed(m, &mu_common::paths::mu_home())))
                .collect();
            if !candidates.is_empty() && ready.is_empty() {
                let names: Vec<String> = candidates.iter().map(|s| s.name()).collect();
                return Err(format!(
                    "no gateway backend is installed: {} are present but omp or pi is not under {}; install one with `mu dependencies install omp` or `mu dependencies install pi`, or add a key with `mu auth add <provider>`, or set MU_GATEWAY_URL and MU_GATEWAY_TOKEN",
                    names.join(", "),
                    mu_common::paths::mu_home().join("bin").display()
                ));
            }
            return match ready.as_slice() {
                [only] => Ok((*only).clone()),
                [] => Err(format!(
                    "no gateway is set up: a model that no API key or sign-in in mu serves needs one. Add a key with `mu auth add <provider>` or /login, or install a gateway backend (`mu dependencies install omp` or `mu dependencies install pi`), or set MU_GATEWAY_URL and MU_GATEWAY_TOKEN (no plugin in {} provides `{kind}`; loaded: {})",
                    dir.display(),
                    found()
                )),
                many => {
                    let names: Vec<String> = many.iter().map(|s| s.name()).collect();
                    Err(format!(
                        "no gateway chosen: {} each provide `{kind}`; set `[gateway] plugin = \"<name>\"` in config.toml to pick one, or set MU_GATEWAY_URL and MU_GATEWAY_TOKEN",
                        names.join(", ")
                    ))
                }
            };
        };
        let slot = slots.iter().find(|s| s.native().is_some() && s.name() == name).ok_or_else(|| {
            format!(
                "no gateway: [gateway] plugin `{name}` is not loaded from {} (loaded: {}); install it there, change [gateway] plugin, or set MU_GATEWAY_URL and MU_GATEWAY_TOKEN",
                dir.display(),
                found()
            )
        })?;
        if slot.native().and_then(|m| m.provider.as_deref()) != Some(kind) {
            return Err(format!(
                "no gateway: [gateway] plugin `{name}` has no `provider = \"{kind}\"` in its plugin.toml (loaded: {}); set MU_GATEWAY_URL and MU_GATEWAY_TOKEN to bypass it",
                found()
            ));
        }
        Ok(slot.clone())
    }

    pub(crate) async fn provider_endpoint(&self, kind: &str) -> Result<(String, String), String> {
        let slot = self.provider_slot(kind)?;
        let proc = self.ensure(&slot).await?;
        let v = proc
            .request(
                "provider/endpoint",
                json!({"clientPid": std::process::id(), "start": true}),
                Some(Duration::from_secs(45)),
            )
            .await?;
        match (v["baseUrl"].as_str(), v["token"].as_str()) {
            (Some(b), Some(t)) => Ok((b.trim_end_matches('/').into(), t.into())),
            _ => Err("gateway plugin returned no endpoint".into()),
        }
    }

    /// The endpoint of a gateway that is already running: `MU_GATEWAY_URL`, else the gateway plugin when its
    /// process is up and reports one. Never starts anything.
    pub fn gateway_peek(self: &Rc<Self>) -> mu_provider::provider::endpoint::PeekFn {
        let host = self.clone();
        Rc::new(move || -> mu_provider::provider::endpoint::BoxPeek {
            let host = host.clone();
            Box::pin(async move {
                if let Some(r) = mu_provider::gateway::env_endpoint() {
                    return r.ok();
                }
                let slot = host.provider_slot("gateway").ok()?;
                let proc = slot.proc.borrow().clone()?;
                let v = proc
                    .request(
                        "provider/endpoint",
                        json!({"clientPid": std::process::id(), "start": false}),
                        Some(Duration::from_secs(5)),
                    )
                    .await
                    .ok()?;
                Some((v["baseUrl"].as_str()?.trim_end_matches('/').into(), v["token"].as_str()?.into()))
            })
        })
    }

    /// The gateway plugin's price list (`provider/prices`), as JSON text.
    pub fn gateway_prices(self: &Rc<Self>) -> mu_provider::provider::endpoint::PricesFn {
        let host = self.clone();
        Rc::new(move || -> mu_provider::provider::endpoint::BoxPrices {
            let host = host.clone();
            Box::pin(async move {
                if std::env::var_os("MU_GATEWAY_URL").is_some_and(|u| !u.is_empty()) {
                    return Err("MU_GATEWAY_URL serves no price list".into());
                }
                let slot = host.provider_slot("gateway")?;
                let proc = host.ensure(&slot).await?;
                let v = proc.request("provider/prices", json!({}), Some(Duration::from_secs(60))).await?;
                Ok(v.to_string())
            })
        })
    }

    /// Some gateway is chosen: `MU_GATEWAY_URL`, or a plugin by `[gateway] plugin` or as the only one installed.
    pub fn gateway_available(&self) -> bool {
        mu_provider::gateway::env_endpoint().is_some() || self.provider_slot("gateway").is_ok()
    }

    /// A gateway plugin is installed and `MU_GATEWAY_URL` does not bypass it: asking it to sign in can work.
    pub fn has_gateway_plugin(&self) -> bool {
        std::env::var_os("MU_GATEWAY_URL").is_none_or(|u| u.is_empty()) && self.provider_slot("gateway").is_ok()
    }

    /// The providers the gateway plugin can sign in to (`provider/logins`). Empty when there is no gateway
    /// plugin, when `MU_GATEWAY_URL` bypasses it, or when the plugin has no sign-in to offer.
    pub async fn gateway_logins(&self) -> Result<Vec<GatewayLogin>, String> {
        if !self.has_gateway_plugin() {
            return Ok(Vec::new());
        }
        let slot = self.provider_slot("gateway")?;
        let proc = self.ensure(&slot).await?;
        let v = match proc.request("provider/logins", json!({}), Some(Duration::from_secs(20))).await {
            Ok(v) => v,
            Err(e) if is_method_not_found(&e) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let rows = v["providers"].as_array().map(Vec::as_slice).unwrap_or_default();
        Ok(rows
            .iter()
            .filter_map(|p| {
                let label = p["label"].as_str().filter(|l| !l.is_empty())?;
                Some(GatewayLogin { id: p["id"].as_str().map(String::from), label: label.into() })
            })
            .collect())
    }

    /// Asks the gateway plugin which program signs in to `provider` (`None`: the plugin's own picker). The
    /// caller runs it on the user's terminal and then calls `gateway_login_done`.
    pub async fn gateway_login(&self, provider: Option<&str>) -> Result<GatewayLoginCommand, String> {
        let slot = self.provider_slot("gateway")?;
        let proc = self.ensure(&slot).await?;
        let params = provider.map_or_else(|| json!({}), |p| json!({"provider": p}));
        let v = proc
            .request("provider/login", params, Some(Duration::from_secs(45)))
            .await
            .map_err(|e| if is_method_not_found(&e) { "the gateway plugin has no sign-in".to_string() } else { e })?;
        let argv: Vec<String> = v["command"]
            .as_array()
            .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
            .unwrap_or_default();
        if argv.is_empty() {
            return Err("the gateway plugin returned no sign-in command".into());
        }
        let env = v["env"]
            .as_object()
            .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        Ok(GatewayLoginCommand { argv, env })
    }

    /// Tells the gateway plugin the sign-in program has exited, so it can seal what that wrote.
    pub async fn gateway_login_done(&self) -> Result<(), String> {
        let slot = self.provider_slot("gateway")?;
        let proc = self.ensure(&slot).await?;
        match proc.request("provider/login_done", json!({}), Some(Duration::from_secs(20))).await {
            Err(e) if !is_method_not_found(&e) => Err(e),
            _ => Ok(()),
        }
    }

    /// The gateway endpoint `GatewaySource` resolves: `MU_GATEWAY_URL` if set, else the gateway plugin.
    pub fn gateway_start(self: &Rc<Self>) -> mu_provider::provider::endpoint::StartFn {
        let host = self.clone();
        mu_provider::provider::endpoint::start_fn(move || {
            let host = host.clone();
            async move {
                match mu_provider::gateway::env_endpoint() {
                    Some(r) => r.map_err(|e| e.to_string()),
                    None => host.provider_endpoint("gateway").await,
                }
            }
        })
    }

    pub async fn shutdown_all(&self) {
        let slots = self.slots.borrow().clone();
        for s in &slots {
            let p = s.proc.borrow().clone();
            if let Some(p) = p {
                stop_slot(s, &p).await;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn slot(&self, i: usize) -> Rc<Slot> {
        self.slots.borrow()[i].clone()
    }
}
