//! The todo list's data: what the `todo` tool keeps and the UI shows.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Pending,
    InProgress,
    Completed,
    Abandoned,
    Blocked,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct Task {
    pub content: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
pub struct Phase {
    pub name: String,
    pub tasks: Vec<Task>,
}
