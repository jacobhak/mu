//! Latest subscription limits for a profile. All timestamps are Unix milliseconds.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitsSnapshot {
    /// Time of the last successful source refresh, even if it returned no accounts.
    pub fetched_at: i64,
    pub accounts: Vec<AccountLimits>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitsSource {
    Gateway,
    Antigravity,
    // Wire 32 readers reject unknown source tags. The provider distinguishes CLI accounts.
    #[serde(rename = "codex")]
    Cli,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AccountKey {
    pub provider: String,
    pub id: AccountId,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountId {
    Email(String),
    Account(String),
    Organization(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountLimits {
    /// `None` is not a key: keep unidentified rows separate.
    pub identity: Option<AccountKey>,
    pub source: LimitsSource,
    pub fetched_at: i64,
    pub provider: String,
    pub account_label: Option<String>,
    pub plan: Option<String>,
    pub limits: Vec<UsageLimit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub id: String,
    pub label: String,
    pub window_id: Option<String>,
    pub window_label: Option<String>,
    pub duration_ms: Option<i64>,
    pub resets_at: Option<i64>,
    pub tier: Option<String>,
    pub model_id: Option<String>,
    pub shared: Option<bool>,
    pub shared_group: Option<String>,
    /// `None` when no fraction can be computed. Overage can exceed 1.
    pub used_fraction: Option<f64>,
    pub status: Option<String>,
}
