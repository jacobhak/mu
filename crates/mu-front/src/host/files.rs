//! Reading and writing arbitrary files on the host: what `/open` and `/upload` use when no attach
//! helper carries the bytes. Unlike `plans`, there is no list of offered paths: a client that can
//! attach to the agent's socket is as trusted as the agent's user (it can read `auth.json` anyway).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const READ_BYTES: &str = "read_bytes";
pub const WRITE_BYTES: &str = "write_bytes";

/// The largest file sent over the attach stream; its base64 stays under the 64 MiB line limit.
pub const STREAM_FILE_MAX: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadBytes {
    pub path: PathBuf,
    pub max: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadReply {
    pub size: u64,
    pub data_b64: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WriteBytes {
    pub path: PathBuf,
    pub data_b64: String,
}
