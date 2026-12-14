//! Account rate-limit quota from `codex app-server`'s `account/rateLimits/read` RPC.

use crate::client::{Client, SpawnOpts};
use anyhow::{Result, anyhow};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);

/// One rate-limit window reported by Codex (e.g. 5h or weekly).
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// Human label such as `"5h"` or `"weekly"`.
    pub window: String,
    /// Percentage used, `0.0..=100.0`.
    pub used_percent: f64,
    /// Unix seconds the window resets at, if reported.
    pub resets_at: Option<i64>,
}

/// Parsed account rate limits snapshot from `account/rateLimits/read`.
#[derive(Debug, Clone, PartialEq)]
pub struct RateLimitsReport {
    pub account_id: Option<String>,
    pub email: Option<String>,
    pub plan_type: Option<String>,
    pub buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireResponse {
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    rate_limits: Option<WireLimit>,
    #[serde(default)]
    rate_limits_by_limit_id: BTreeMap<String, WireLimit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireLimit {
    #[serde(default)]
    plan_type: Option<String>,
    #[serde(default)]
    primary: Option<WireWindow>,
    #[serde(default)]
    secondary: Option<WireWindow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireWindow {
    used_percent: Option<f64>,
    window_duration_mins: Option<i64>,
    resets_at: Option<i64>,
}

/// Format a Codex `windowDurationMins` into a concise window label (`5h`, `weekly`, etc.).
pub fn format_window(mins: Option<i64>, fallback: &str) -> String {
    match mins {
        Some(10080) => "weekly".into(),
        Some(m) if m > 0 && m % 1440 == 0 => format!("{}d", m / 1440),
        Some(m) if m > 0 && m % 60 == 0 => format!("{}h", m / 60),
        Some(m) if m > 0 => format!("{m}m"),
        _ => fallback.into(),
    }
}

/// Parse a `account/rateLimits/read` or `account/rateLimits/updated` JSON payload.
pub fn parse_rate_limits(value: &Value, email: Option<String>) -> Option<RateLimitsReport> {
    let wire: WireResponse = serde_json::from_value(value.clone()).ok()?;
    let limit = wire
        .rate_limits_by_limit_id
        .get("codex")
        .or(wire.rate_limits.as_ref())
        .or_else(|| wire.rate_limits_by_limit_id.values().next())?;
    let mut buckets = Vec::new();
    for (win, fallback) in [(&limit.primary, "primary"), (&limit.secondary, "secondary")] {
        if let Some(w) = win
            && let Some(pct) = w.used_percent.filter(|f| f.is_finite())
        {
            buckets.push(Bucket {
                window: format_window(w.window_duration_mins, fallback),
                used_percent: pct.clamp(0.0, 100.0),
                resets_at: w.resets_at.filter(|s| *s > 0),
            });
        }
    }
    if buckets.is_empty() {
        return None;
    }
    Some(RateLimitsReport { account_id: wire.account_id, email, plan_type: limit.plan_type.clone(), buckets })
}

/// Fetch Codex rate limits via a short-lived `codex app-server` invocation.
/// Returns `Ok(None)` if the executable does not exist or is not signed in.
pub async fn fetch(command: &Path) -> Result<Option<RateLimitsReport>> {
    if !command.is_file() {
        return Ok(None);
    }
    let mut opts = SpawnOpts::new(command.to_path_buf(), std::env::temp_dir());
    opts.init_timeout = TIMEOUT;
    opts.request_timeout = TIMEOUT;

    let client = Client::spawn(opts).await?;
    let handle = client.handle();
    let acct = handle.account_read().await.ok();
    if acct.as_ref().is_some_and(|a| a.account.is_none() && a.requires_openai_auth) {
        let _ = client.close().await;
        return Ok(None);
    }
    let email = acct.and_then(|a| a.account).and_then(|a| a.email);
    let raw = handle.account_rate_limits_read().await.map_err(|e| anyhow!("account/rateLimits/read failed: {e}"));
    let _ = client.close().await;
    let raw = raw?;
    Ok(parse_rate_limits(&raw, email))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_real_codex_rate_limits_payload() {
        let payload = json!({
            "accountId": "acct-123",
            "rateLimits": {
                "limitId": "codex",
                "planType": "prolite",
                "primary": { "usedPercent": 100, "windowDurationMins": 10080, "resetsAt": 1797738229 },
                "secondary": { "usedPercent": 42.5, "windowDurationMins": 300, "resetsAt": 1797200000 }
            }
        });
        let r = parse_rate_limits(&payload, Some("u@example.com".into())).unwrap();
        assert_eq!(r.account_id.as_deref(), Some("acct-123"));
        assert_eq!(r.email.as_deref(), Some("u@example.com"));
        assert_eq!(r.plan_type.as_deref(), Some("prolite"));
        assert_eq!(r.buckets.len(), 2);
        assert_eq!(r.buckets[0].window, "weekly");
        assert!((r.buckets[0].used_percent - 100.0).abs() < 1e-9);
        assert_eq!(r.buckets[0].resets_at, Some(1797738229));
        assert_eq!(r.buckets[1].window, "5h");
        assert!((r.buckets[1].used_percent - 42.5).abs() < 1e-9);
    }

    #[test]
    fn format_window_labels() {
        assert_eq!(format_window(Some(300), "primary"), "5h");
        assert_eq!(format_window(Some(10080), "primary"), "weekly");
        assert_eq!(format_window(Some(2880), "primary"), "2d");
        assert_eq!(format_window(Some(45), "primary"), "45m");
        assert_eq!(format_window(None, "primary"), "primary");
    }
}
