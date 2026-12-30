//! Shared front-end wire types, reducers, dialogs, semantic blocks, keymaps and input flows. Of the workspace
//! crates, it may depend only on `mu-base`, `mu-common` and `mu-github` (`scripts/check-front-deps.sh`).
//! Local process and Unix-socket helpers require the opt-in `local-host` feature.

pub mod agent_view;
pub mod approve;
pub mod artifact;
pub mod ask;
#[cfg(feature = "local-host")]
pub mod attach;
pub mod bell;
pub mod block;
pub mod cache;
pub mod capability;
#[cfg(feature = "local-host")]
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
