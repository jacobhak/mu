//! First-class Codex CLI (`codex app-server`) runtime client, probe, and quota fetcher for mu.
//!
//! Speaks Codex's bidirectional newline-delimited JSON-RPC 2.0 protocol over stdio (`--listen stdio://`).

pub mod client;
pub mod probe;
pub mod protocol;
pub mod usage;

pub use client::{Client, ClientHandle, Event, RpcCallError, SpawnOpts};
pub use probe::{Readiness, probe_readiness, resolve_command};
