//! What the terminal UI asks of the machine the agent runs on: model lists, stored keys, MCP
//! servers, the session directory, plugins. The UI never holds the provider registry, the context or
//! the plugin host; it holds a `Host` and calls it by name with JSON arguments, which is also the
//! wire form of a remote client.
//!
//! One implementation runs in this process (`local::LocalHost`, answering from the objects the UI used
//! to hold); the other sends the request over a byte stream (stage 4 of the UI and agent split).
//! A call to the local host usually answers at once (`Answer::Ready`); a slow one (a network call,
//! a program) or any call to a remote host is `Answer::Pending`, and the UI handles the reply as a
//! `UiMsg`, as it handles every result of background work.
//!
//! A surface (one row of the host-state inventory) is one module under this one: its argument and reply
//! types (plain serde data, never an `Rc`, a handle or a `'static` definition), a name constant per
//! call, and `register`, which adds the local handlers. The UI calls with `App::host_call(NAME, &args,
//! |app, reply| …)`.
//!
//! Values the host sends unasked arrive as `Pushed` and are routed by `App::on_pushed`.

pub mod chatgpt;
pub mod completion;
pub mod custom;
pub mod cwd;
pub mod files;
pub mod gateway_login;
pub mod keys;
pub mod local;
pub mod mcp;
pub mod mcp_login;
pub mod memory;
pub mod models;
pub mod plans;
pub mod remote;
pub mod results;
pub mod sessions;
pub mod startup;
pub mod state;
pub mod web;

use std::path::PathBuf;

pub use mu_front::host::{
    Answer, Deferred, Host, HostInfo, Pushed, Reply, Tunnel, TunnelIn, call, decode, encode, pending, ready,
};

static FACTS: std::sync::OnceLock<HostInfo> = std::sync::OnceLock::new();

/// Records what the host said about itself, for the code that shortens host paths on screen.
pub(crate) fn set_facts(info: HostInfo) {
    let _ = FACTS.set(info);
}

/// The host's home directory, to show a path under it as `~`. Without facts (tests), this process's.
pub(crate) fn host_home() -> Option<String> {
    match FACTS.get() {
        Some(i) => Some(i.home.display().to_string()),
        None => std::env::var("HOME").ok(),
    }
    .filter(|h| !h.is_empty())
}

pub(crate) fn host_tmp() -> PathBuf {
    FACTS.get().map_or_else(std::env::temp_dir, |i| i.tmp.clone())
}

pub(crate) fn host_profile() -> Option<String> {
    match FACTS.get() {
        Some(i) => i.profile.clone(),
        None => mu_common::paths::profile(),
    }
    .filter(|p| !p.is_empty())
}
