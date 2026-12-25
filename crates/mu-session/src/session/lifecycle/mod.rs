//! Session lifecycle: Active or Archived (`mu_base::lifecycle`), independent of processes.
//! `reducer` decides, `store` persists, `coordinator` is the holder's side and `list` the host's.
mod coordinator;
mod list;
mod reducer;
mod route;
mod store;

pub use coordinator::{Coordinator, InputReceipt, SettledReply, Unfinished};
pub use reducer::{AgentRefusal, Holder, Interruption, Live, Staged, State, Work, project};
pub(crate) use store::file_stamp;
pub use store::{Missing, Store, Writer};

#[cfg(test)]
mod tests;
