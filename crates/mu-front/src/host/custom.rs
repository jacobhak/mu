//! The custom endpoints panel's calls: what a new or an existing endpoint's panel starts from, the
//! `/models` check, and the save. The handlers live with the host that answers.

use super::credential::KeyChoice;
use super::endpoint::{EndpointDef, KeyStatus};
use mu_base::custom::CustomRow;
use serde::{Deserialize, Serialize};

pub const CUSTOM_OPEN: &str = "custom_open";
pub const CUSTOM_GET: &str = "custom_get";
pub const CUSTOM_ENV: &str = "custom_env";
pub const CUSTOM_FETCH: &str = "custom_fetch";
pub const CUSTOM_SAVE: &str = "custom_save";

/// The files a save writes, named on the first screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Destinations {
    pub providers: String,
    pub auth: String,
}

/// What the endpoint's `/models` check reads: the endpoint, and its credential (`None` when it
/// takes none).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    pub id: String,
    pub base_url: String,
    pub credential: Option<KeyChoice>,
}

/// What Save writes. `listed` is the listing that was read; it is cached once the definition is saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub provider: EndpointDef,
    pub entry: Option<KeyChoice>,
    /// An existing definition is replaced rather than added.
    pub editing: bool,
    /// Whether the user chose how the key is taken; false leaves a stored key as it is.
    pub key_changed: bool,
    pub listed: Option<Vec<CustomRow>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Fetch {
    Listed(Vec<CustomRow>),
    /// The credential could not be resolved: a variable is not set, a command failed.
    Credential(String),
    /// The endpoint refused the credential (401 or 403).
    Rejected(String),
    /// Anything else: unreachable, another status, or a listing mu cannot read.
    Failed(String),
}

/// What a new endpoint's panel needs: which ids are taken, and the files a save writes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Open {
    /// Ids of the custom definitions.
    pub names: Vec<String>,
    /// Ids that hold a stored credential.
    pub keys: Vec<String>,
    pub dests: Destinations,
}

/// An existing endpoint, as its panel starts: `def` is `None` when there is none by that id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edit {
    pub def: Option<EndpointDef>,
    pub status: KeyStatus,
    pub dests: Destinations,
}

/// What a Save left behind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Saved,
    Failed {
        message: String,
        /// The definition is saved though the credential is not.
        written: bool,
    },
}
