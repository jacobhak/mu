//! Protocol and foundation types for mu: messages, events, the tool contract and leaf helpers.
//! Nothing here starts a model request, a tool or a session.

pub mod artifact;
pub mod ask_nudge;
pub mod auth;
pub mod catchup;
pub mod chart;
pub mod chatgpt;
pub mod config;
pub mod contracts;
pub mod custom;
pub mod events;
pub mod git;
pub mod image;
pub mod jsoncache;
pub mod jtd;
pub mod live;
pub mod mcp;
pub mod mem;
pub mod message;
pub mod model_config;
pub mod models;
pub mod permissions;
pub mod pi_import;
pub mod prlink;
pub mod process;
pub mod pty;
pub mod roles;
pub mod runtime;
pub mod schema;
pub mod secrets;
pub mod text;
pub mod todo;
pub mod tool;
pub mod tool_summary;
pub mod web_search;
pub mod wire;
