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

mod agent_defaults;
pub mod chatgpt;
pub mod completion;
pub mod context;
pub mod custom;
pub mod cwd;
pub mod dependencies;
mod diagnostics;
pub mod files;
pub mod gateway_login;
mod github;
pub mod history;
pub mod images;
pub mod keys;
pub mod local;
pub mod mcp;
pub mod mcp_login;
pub mod memory;
mod mobile_recent;
pub mod models;
mod onboarding;
pub mod permissions;
pub mod plans;
pub mod remote;
mod remotes;
pub mod review;
pub mod schedule;
pub mod sessions;
pub mod startup;
pub mod state;
mod usage;
pub mod web;

pub use local::call_with_push;
pub use mu_front::host::{
    Answer, Deferred, Host, HostInfo, Pushed, Reply, Tunnel, TunnelIn, call, decode, encode, host_home, host_profile,
    host_tmp, pending, ready,
};
