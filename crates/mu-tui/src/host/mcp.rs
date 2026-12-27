//! MCP servers and plugin status (table row "MCP"): the configured servers and their state, changes to
//! the config files, trust, and bringing the running servers in line.

use super::local::{Local, Previews, Registry};
use super::{Answer, pending, ready};
use mu_base::mcp::Found;
use mu_common::paths;
use mu_front::mcp::wizard::literal_values;
use mu_tools::mcp::config::{self, Entry, Kind};
use mu_tools::mcp::discover::{self, Roots};
use mu_tools::mcp::store::{self, Level};
use mu_tools::mcp::trust;
use mu_tools::plugin::host::McpInfo;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub use mu_front::host::mcp::{
    Applied, FoundRow, MCP_ADD, MCP_APPLY, MCP_ENV_SET, MCP_NAMES, MCP_RECONNECT, MCP_REMOVE, MCP_SERVERS,
    MCP_SET_ENABLED, MCP_TRUST, MCP_UNTRUST, McpServers, NewEntry, Reconnected, ServerRow,
};
use mu_front::host::mcp::{Edit, Inspection, MCP_EDIT, MCP_INSPECT, Options};
pub use mu_front::host::mcp_login::MCP_AFTER_LOGIN;

/// An import listing: the directory it was made in and what it found.
type Listing = (PathBuf, Vec<Found>);

/// The entries import listings found, which `MCP_ADD` names by row: they stay on this host.
#[derive(Default)]
pub(super) struct Held {
    last: RefCell<Option<Listing>>,
    previews: Previews<Listing>,
}

pub(super) fn register(r: &mut Registry) {
    r.add(MCP_SERVERS, servers);
    r.add(MCP_APPLY, apply);
    r.add(MCP_RECONNECT, reconnect);
    r.add(MCP_TRUST, trust_files);
    r.add(MCP_UNTRUST, untrust);
    r.add(MCP_AFTER_LOGIN, after_login);
    r.add(MCP_NAMES, names);
    r.add(MCP_ENV_SET, env_set);
    r.add(MCP_ADD, add);
    r.add(MCP_REMOVE, remove);
    r.add(MCP_SET_ENABLED, set_enabled);
    r.add(MCP_INSPECT, inspect);
    r.add(MCP_EDIT, edit);
}

/// `scheme://host` of a url: paths, queries and credentials may carry secrets.
fn origin(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return String::new() };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    format!("{scheme}://{}", authority.rsplit('@').next().unwrap_or(authority))
}

fn describe(info: &McpInfo, name: &str) -> String {
    if info.needs_login {
        format!("needs login: /mcp login {name}")
    } else if info.failed {
        "failed to list its tools".into()
    } else if info.listed {
        format!("{} tools{}", info.tools.len(), if info.running { ", running" } else { "" })
    } else {
        "not connected yet; its tools are listed on first use".into()
    }
}

/// The tool names under a server's status line, as many as fit.
fn tool_names(info: &McpInfo) -> String {
    const SHOWN: usize = 8;
    let mut s: String = info.tools.iter().take(SHOWN).map(|t| format!("\n  {t}")).collect();
    if info.tools.len() > SHOWN {
        s.push_str(&format!("\n  … and {} more", info.tools.len() - SHOWN));
    }
    s
}

fn level_of(l: &Local, e: &Entry, user_file: &std::path::Path) -> String {
    if e.file == user_file {
        "user".to_string()
    } else if e.file == l.cwd().join(".mu/mcp.json") {
        "project (.mu/mcp.json)".to_string()
    } else if e.file.starts_with(l.cwd()) {
        e.file.strip_prefix(l.cwd()).unwrap_or(&e.file).display().to_string()
    } else {
        e.file.display().to_string()
    }
}

fn state_of(l: &Local, e: &Entry) -> String {
    if !e.trusted {
        return "(untrusted)".into();
    }
    if !e.enabled {
        return "disabled".into();
    }
    match l.plugins.mcp_info(&e.server.name) {
        Some(i) => describe(&i, &e.server.name),
        None => "enabled, not loaded yet: /mcp reload".into(),
    }
}

fn server_row(l: &Local, e: &Entry, user_file: &std::path::Path) -> ServerRow {
    let s = &e.server;
    ServerRow {
        name: s.name.clone(),
        kind_label: s.kind_label().to_string(),
        target: match &s.kind {
            Kind::Http { url, .. } => origin(url),
            Kind::Stdio { command, .. } => command.clone(),
        },
        level: level_of(l, e, user_file),
        state: state_of(l, e),
        enabled: e.enabled,
        needs_login: l.plugins.mcp_info(&s.name).is_some_and(|i| i.needs_login),
        wants_oauth: s.wants_oauth(),
    }
}

fn inspect(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |name: String| {
        let agent = paths::profile_home();
        let cwd = l.cwd();
        let (all, _) = config::load_all(&cwd, &agent);
        let e = all
            .iter()
            .find(|e| e.server.name == name)
            .ok_or_else(|| format!("no MCP server `{name}` is configured"))?;
        let editable_level =
            [Level::User, Level::Project].into_iter().find(|level| e.file == store::file_for(*level, &cwd, &agent));
        let tools = if e.trusted && e.enabled {
            l.plugins.mcp_info(&name).filter(|i| i.listed && !i.failed && !i.needs_login).map(|i| i.tools)
        } else {
            None
        };
        Ok(Inspection {
            server: server_row(l, e, &agent.join("mcp.json")),
            trusted: e.trusted,
            editable_level,
            timeout_ms: e.server.timeout_ms,
            instructions: e.server.instructions,
            tools,
        })
    })
}

fn edit(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |Edit { name, level, options }: Edit| {
        store::edit_options(level, &l.cwd(), &paths::profile_home(), &name, |entry| match options {
            Options::Timeout(Some(ms)) => {
                entry.insert("timeout".into(), json!(ms));
            }
            Options::Timeout(None) => {
                entry.shift_remove("timeout");
            }
            Options::Instructions(on) => {
                entry.insert("instructions".into(), json!(on));
            }
        })
    })
}

fn servers(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |with_found: bool| {
        let agent = l.profile_home.clone();
        let cwd = l.cwd();
        let (all, warnings) = config::load_all(&cwd, &agent);
        let user_file = agent.join("mcp.json");
        let mut preview = None;
        let found = if with_found {
            let roots = Roots { home: l.home.dir().to_path_buf(), cwd, agent_dir: agent };
            let found = discover::scan(&roots, &all);
            let listing = (roots.cwd, found.clone());
            preview = Some(l.mcp.previews.hold(listing.clone()));
            *l.mcp.last.borrow_mut() = Some(listing);
            found
        } else {
            Vec::new()
        };
        let found = found
            .into_iter()
            .map(|f| FoundRow {
                secrets: literal_values(&f.entry),
                tool: f.tool,
                name: f.name,
                kind: f.kind,
                target: f.target,
            })
            .collect();
        let servers = all.iter().map(|e| server_row(l, e, &user_file)).collect();
        Ok(McpServers { servers, warnings, found, preview })
    })
}

/// Re-reads the config and brings the running servers in line with it. New and changed servers are
/// connected so their tools are known right away.
fn apply(l: &Rc<Local>, args: Value) -> Answer {
    pending(args, |show_warnings: bool| {
        let (plugins, cwd) = (l.plugins.clone(), l.cwd());
        async move {
            let (servers, warnings) = config::load(&cwd, &paths::profile_home());
            let sync = plugins.mcp_sync(servers).await;
            if !sync.added.is_empty() || !sync.changed.is_empty() {
                plugins.list_missing_until(&CancellationToken::new()).await;
            }
            let mut lines: Vec<String> = Vec::new();
            if show_warnings {
                lines.extend(warnings.into_iter().map(|w| format!("warning: {w}")));
            }
            lines.extend(sync.removed.iter().map(|n| format!("mcp:{n}: stopped")));
            for (verb, names) in [("added", &sync.added), ("restarted on its new config", &sync.changed)] {
                for n in names {
                    lines.push(match plugins.mcp_info(n) {
                        Some(i) => format!("mcp:{n}: {verb}; {}{}", describe(&i, n), tool_names(&i)),
                        None => format!("mcp:{n}: {verb}; gone"),
                    });
                }
            }
            if lines.is_empty() {
                lines.push("no change to the running servers".into());
            }
            Ok(Applied { lines, refresh: !sync.is_empty() })
        }
    })
}

fn reconnect(l: &Rc<Local>, args: Value) -> Answer {
    pending(args, |(name, verbose): (String, bool)| {
        let plugins = l.plugins.clone();
        async move {
            let t = Instant::now();
            let (tools, changed) = plugins.mcp_reconnect(&name).await?;
            let ms = t.elapsed().as_millis() as u64;
            let listing = if verbose {
                plugins.mcp_info(&name).map(|i| tool_names(&i)).unwrap_or_default()
            } else {
                String::new()
            };
            Ok(Reconnected { tools, changed, ms, listing })
        }
    })
}

/// Trusts each file's server set as the offer showed it; `None` trusts what is waiting.
fn trust_files(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |files: Option<Vec<(PathBuf, String)>>| {
        let files = match files {
            Some(f) => f,
            None => config::untrusted_files(&l.cwd(), &paths::profile_home())
                .into_iter()
                .map(|(file, digest, _)| (file, digest))
                .collect(),
        };
        for (file, digest) in &files {
            trust::trust(file, digest).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        Ok(files.len())
    })
}

fn untrust(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |(): ()| {
        let cwd = l.cwd();
        for file in config::candidate_files(&cwd, &paths::profile_home()) {
            if trust::is_project_file(&cwd, &file) {
                trust::untrust(&file);
            }
        }
        Ok(())
    })
}

fn after_login(l: &Rc<Local>, args: Value) -> Answer {
    pending(args, |name: String| {
        let plugins = l.plugins.clone();
        async move { plugins.after_login(&name).await }
    })
}

fn names(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |(): ()| Ok(l.plugins.mcp_names()))
}

/// Whether a variable is set and non-empty. Unlike the key flow's check, blanks and non-UTF-8 count.
fn env_set(_: &Rc<Local>, args: Value) -> Answer {
    ready(args, |names: Vec<String>| {
        Ok(names.into_iter().filter(|n| std::env::var_os(n).is_some_and(|v| !v.is_empty())).collect::<Vec<_>>())
    })
}

/// Writes the server; an imported one takes the entry the listing kept for its row.
fn add(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |(level, name, entry): (Level, String, NewEntry)| {
        let listed = |listing: Option<Listing>, row: usize| {
            listing
                .filter(|(dir, _)| *dir == l.cwd())
                .and_then(|(_, mut found)| (row < found.len()).then(|| found.swap_remove(row).entry))
                .ok_or_else(|| {
                    format!("no discovered server is listed as {}; list the servers again", row.saturating_add(1))
                })
        };
        let (entry, imported) = match entry {
            NewEntry::Typed(entry) => (entry, false),
            NewEntry::Found(row) => (listed(l.mcp.last.borrow().clone(), row)?, true),
            NewEntry::Previewed { preview, row } => (listed(l.mcp.previews.get(&preview), row)?, true),
        };
        if imported {
            store::add_import(level, &l.cwd(), &l.profile_home, &name, entry)
        } else {
            store::add(level, &l.cwd(), &l.profile_home, &name, entry)
        }
    })
}

fn remove(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |name: String| store::remove(&l.cwd(), &paths::profile_home(), &name))
}

fn set_enabled(l: &Rc<Local>, args: Value) -> Answer {
    ready(args, |(name, on): (String, bool)| store::set_enabled(&l.cwd(), &paths::profile_home(), &name, on))
}
