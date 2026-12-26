//! Start-up: what the UI shows or asks when it opens, and the handful of settings it reads from the
//! host's config.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const STARTUP: &str = "startup";
/// `/detach`: leave the agent running and end this client. Only an attached client has anyone to leave.
pub const DETACH: &str = "detach";
/// `/reconnect`: connect to the agent again now. Only an attached client has a connection.
pub const RECONNECT: &str = "reconnect";

/// One MCP server of an untrusted project file, with its definition as written.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UntrustedServer {
    pub name: String,
    pub written: String,
}

/// A project MCP file that is off until the user trusts it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UntrustedFile {
    pub file: PathBuf,
    pub digest: String,
    pub servers: Vec<UntrustedServer>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Startup {
    /// Warnings to show above the first prompt: the key store, plugins that did not start.
    pub warnings: Vec<String>,
    /// omp's model config can be copied: the lines that list what would be, and where it goes.
    pub import_offer: Option<ImportOffer>,
    /// The same for pi's setup.
    #[serde(default)]
    pub pi_import_offer: Option<ImportOffer>,
    pub untrusted_mcp: Vec<UntrustedFile>,
    /// `@`-imports of context files that were refused until their directory is trusted.
    #[serde(default)]
    pub refused_imports: Vec<super::context::RefusedImport>,
    /// Ghost-text prediction is on.
    pub predict: bool,
}

/// What can be copied from another tool into this profile.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportOffer {
    #[serde(default = "omp")]
    pub source: String,
    pub lines: Vec<String>,
    pub models_path: PathBuf,
    /// Echoed in `import_models` to apply only what these lines showed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// The `source` of an offer from omp.
pub fn omp() -> String {
    "omp".into()
}
