//! What a mu front end shares: the client side of the wire, the reducer, dialogs, semantic blocks, the keymap
//! and the flows that own input. It depends on `mu-base` and `mu-common` only (checked by
//! `scripts/check-front-deps.sh`) and draws nothing.

pub mod agent_view;
pub mod approve;
pub mod artifact;
pub mod ask;
pub mod attach;
pub mod bell;
pub mod block;
pub mod cache;
pub mod capability;
pub mod child;
pub mod commands;
pub mod composer;
pub mod context_cmd;
pub mod dialogs;
pub mod editor;
pub mod flow;
pub mod github;
#[cfg(test)]
mod golden;
pub mod host;
pub mod keymap;
pub mod keys;
pub mod layout;
pub mod limits;
pub mod live_jobs;
pub mod mcp;
pub mod migration;
pub mod open;
pub mod palette;
pub mod partial_json;
pub mod plans;
pub mod recent;
pub mod reply;
pub mod review;
pub mod select;
pub mod stream;
pub mod style;
pub mod terminal;
pub mod text;
pub mod time;
pub mod units;
pub mod unlock;
