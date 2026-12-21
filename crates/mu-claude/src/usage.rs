//! Subscription rate limits from Claude Code's `get_usage` control request.

use crate::client::{Client, SpawnOpts};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub plan: Option<String>,
    pub email: Option<String>,
    pub buckets: Vec<Bucket>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    /// `5h` or `weekly`.
    pub window: String,
    /// `Opus` or `Sonnet` for a model-specific limit.
    pub model: Option<String>,
    pub used_percent: f64,
    /// Unix seconds at which the window resets, if reported.
    pub resets_at: Option<i64>,
}

/// Fetch rate limits using the resolved Claude Code executable and profile, without sending a prompt.
/// Returns `None` when the account does not have subscription rate limits.
pub async fn fetch(command: &Path, config_dir: Option<&Path>) -> Result<Option<Report>> {
    let mut opts = SpawnOpts::new(std::path::absolute(command)?, std::env::temp_dir(), "haiku");
    opts.enable_mu_mcp = false;
    opts.replay_user_messages = false;
    opts.config_dir = config_dir.map(std::path::absolute).transpose()?;
    opts.extra_args = vec!["--safe-mode".into(), "--no-session-persistence".into()];
    // The mobile host call has a 20s deadline for all sources, including subprocess shutdown.
    tokio::time::timeout(TIMEOUT, async {
        let client = Client::spawn(opts).await?;
        let email = nonempty_string(&client.init_response()["account"]["email"]);
        let raw = client.handle().control(json!({"subtype": "get_usage", "skip_behaviors": true})).await;
        let _ = client.close().await;
        parse(&raw.context("Claude Code get_usage failed")?, email)
    })
    .await
    .context("Claude Code usage timed out")?
}

fn parse(raw: &Value, email: Option<String>) -> Result<Option<Report>> {
    let plan = nonempty_string(&raw["subscription_type"]);
    match raw["rate_limits_available"].as_bool() {
        Some(true) => {}
        Some(false) if plan.is_none() => return Ok(None),
        Some(false) => bail!("Claude Code could not read subscription rate limits"),
        None => bail!("Claude Code usage response is missing a rate-limit availability flag"),
    }
    let limits = raw["rate_limits"].as_object().context("Claude Code usage response is missing rate limits")?;
    let mut buckets = Vec::new();
    for (key, window, model) in [
        ("five_hour", "5h", None),
        ("seven_day", "weekly", None),
        ("seven_day_opus", "weekly", Some("Opus")),
        ("seven_day_sonnet", "weekly", Some("Sonnet")),
    ] {
        let Some(limit) = limits.get(key) else { continue };
        let rounded = limit["utilization"].as_f64();
        let used_percent = match rounded {
            Some(100.0) => rounded,
            _ => limit["utilization_precise"].as_f64().or(rounded),
        };
        let Some(used_percent) = used_percent else { continue };
        let resets_at =
            limit["resets_at"].as_str().and_then(|s| s.parse::<jiff::Timestamp>().ok()).map(|t| t.as_second());
        buckets.push(Bucket { window: window.into(), model: model.map(String::from), used_percent, resets_at });
    }
    ensure!(!buckets.is_empty(), "Claude Code usage response has no usable rate-limit buckets");
    Ok(Some(Report { plan, email, buckets }))
}

fn nonempty_string(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_precise_percentages_and_reset_times() {
        let raw = json!({
            "subscription_type": "pro",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": {"utilization": 100, "utilization_precise": 99.9, "resets_at": "2026-12-21T16:10:00+00:00"},
                "seven_day": {"utilization": 55, "utilization_precise": 54.6, "resets_at": "2026-12-23T12:00:00-05:00"},
                "seven_day_opus": null,
                "seven_day_sonnet": null
            }
        });
        let report = parse(&raw, None).unwrap().unwrap();
        assert_eq!(report.plan.as_deref(), Some("pro"));
        assert_eq!(report.email, None);
        assert_eq!(
            report.buckets,
            vec![
                Bucket { window: "5h".into(), model: None, used_percent: 100.0, resets_at: Some(1_797_869_400) },
                Bucket { window: "weekly".into(), model: None, used_percent: 54.6, resets_at: Some(1_798_045_200) },
            ]
        );
    }

    #[test]
    fn includes_only_reported_windows_and_falls_back_to_rounded_usage() {
        let raw = json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": null,
                "seven_day": {"utilization": null, "utilization_precise": null},
                "seven_day_opus": {"utilization": 0, "resets_at": null},
                "seven_day_sonnet": {"utilization": 12},
                "extra_usage": {"utilization": 99}
            }
        });
        let report = parse(&raw, None).unwrap().unwrap();
        assert_eq!(report.plan, None);
        assert_eq!(
            report.buckets,
            vec![
                Bucket { window: "weekly".into(), model: Some("Opus".into()), used_percent: 0.0, resets_at: None },
                Bucket { window: "weekly".into(), model: Some("Sonnet".into()), used_percent: 12.0, resets_at: None },
            ]
        );
    }

    #[test]
    fn distinguishes_no_subscription_from_failed_reads() {
        let unsupported = json!({"subscription_type": null, "rate_limits_available": false});
        assert_eq!(parse(&unsupported, None).unwrap(), None);
        for raw in [
            json!({"subscription_type": "pro", "rate_limits_available": false}),
            json!({"rate_limits_available": true, "rate_limits": null}),
            json!({"rate_limits_available": true, "rate_limits": {"five_hour": {"utilization": "bad"}}}),
            json!({"rate_limits_available": true, "rate_limits": {"extra_usage": {"utilization": 30}}}),
            json!({}),
        ] {
            assert!(parse(&raw, None).is_err(), "accepted invalid usage report: {raw}");
        }
    }
}
