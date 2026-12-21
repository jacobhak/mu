//! Subprocess supervisor, NDJSON protocol, readiness probe, and one-shot helper for driving an
//! installed Claude Code CLI (`claude -p --input-format stream-json --output-format stream-json`).

pub mod client;
pub mod probe;
pub mod protocol;
pub mod usage;

pub use client::{Client, ClientHandle, SpawnOpts, complete_once};
pub use probe::{Readiness, probe_readiness, resolve_command};
pub use protocol::{
    HostReply, HostRequest, HostRequestKind, Inbound, MIN_CLAUDE_VERSION, ModelInfo, PromptPriority, ResultFrame,
    StreamFrame, SystemInit, UserMessage, classify_auth_error, parse_version,
};
