use std::fmt;

/// A request failure with the HTTP status it maps to. `code` is a stable
/// machine-readable string and never contains request data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpError {
    pub status: u16,
    pub code: &'static str,
}

impl OpError {
    pub const fn new(status: u16, code: &'static str) -> Self {
        Self { status, code }
    }

    pub fn body(&self) -> String {
        serde_json::json!({ "error": self.code }).to_string()
    }
}

impl fmt::Display for OpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.status, self.code)
    }
}

impl std::error::Error for OpError {}

pub const BAD_REQUEST: OpError = OpError::new(400, "bad_request");
pub const UNAUTHORIZED: OpError = OpError::new(401, "unauthorized");
pub const NOT_FOUND: OpError = OpError::new(404, "not_found");
pub const METHOD_NOT_ALLOWED: OpError = OpError::new(405, "method_not_allowed");
pub const REVOKED: OpError = OpError::new(409, "revoked");
pub const TOO_LARGE: OpError = OpError::new(413, "too_large");
pub const TIMEOUT: OpError = OpError::new(408, "timeout");
pub const DELIVERY_FAILED: OpError = OpError::new(503, "delivery_failed");
pub const INTERNAL: OpError = OpError::new(500, "internal");

impl From<rusqlite::Error> for OpError {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("mu-push: database error: {e}");
        INTERNAL
    }
}
