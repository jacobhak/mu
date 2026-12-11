//! Subprocess supervisor, ACP JSON-RPC 2.0 protocol, readiness probe, and one-shot helper for
//! driving an installed Antigravity CLI over ACP (`antigravity acp`).

pub mod client;
pub mod probe;
pub mod protocol;
pub mod usage;

pub use client::{Client, ClientHandle, RpcCallError, SpawnOpts, complete_once};
pub use probe::{Readiness, probe_readiness, resolve_command};
pub use protocol::{
    AgentInfo, AuthMethod, ConfigOption, ConfigOptionValue, ContentBlock, EnvVar, HttpHeader, Inbound,
    InitializeResult, JsonRpcError, McpServerConfig, ModelInfo, PermissionDecision, PermissionOption,
    PermissionRequest, PromptResult, PromptUsage, SessionNewResult, SessionUpdate, TierInfo, is_auth_error,
};
