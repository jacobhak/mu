//! What a front end asks of the machine the agent runs on: the name of each call and its argument and
//! reply types (plain serde data). The handlers live with the host that answers.

pub mod complete;
pub mod completion;
pub mod cwd;
pub mod files;
pub mod gateway_login;
pub mod memory;
pub mod models;
pub mod plans;
pub mod sessions;
pub mod startup;
pub mod state;
pub mod web;
