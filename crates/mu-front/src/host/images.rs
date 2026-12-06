//! The bytes of an image a client holds only the metadata of: an older prompt's or result's image
//! comes on attach without its data (`mu_base::image::metadata`), and a client that shows it asks
//! the host that stored it.

use serde::{Deserialize, Serialize};

/// `blob`: the hash the image's metadata names. Answers `ImageReply`.
pub const IMAGE_BYTES: &str = "image_bytes";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageBytes {
    pub blob: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageReply {
    pub data_b64: String,
}
