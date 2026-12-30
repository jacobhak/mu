use mu_base::models::CLAUDE_CODE_PROVIDER;
use mu_front::host::usage::{AccountId, AccountKey, AccountLimits, LimitsSnapshot, LimitsSource, UsageLimit};
use serde_json::Value;
use std::future::Future;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

const CACHE_PATH: &str = "usage/limits.json";
const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(55);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn load_limits(profile_home: &Path) -> Result<Option<LimitsSnapshot>, String> {
    let path = profile_home.join(CACHE_PATH);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| format!("parse {}: {e}", path.display()))
}

fn save_limits(profile_home: &Path, snapshot: &LimitsSnapshot) -> Result<(), String> {
    // Serialize writes so they cannot collide on write_private's per-process temporary path.
    static WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let path = profile_home.join(CACHE_PATH);
    let bytes = serde_json::to_vec(snapshot).map_err(|e| format!("encode limits: {e}"))?;
    let _guard = WRITE.lock().map_err(|e| format!("lock limits cache: {e}"))?;
    mu_common::fs::write_private(&path, &bytes).map_err(|e| format!("write {}: {e}", path.display()))
}

pub(super) struct LimitsRefresh {
    pub(super) snapshot: Option<LimitsSnapshot>,
    pub(super) limits_error: Option<String>,
}

/// Failed or skipped sources retain their cached rows. Missing executables are not errors.
pub(super) async fn refresh_limits(
    profile_home: &Path,
    gateway: impl Future<Output = Result<Vec<AccountLimits>, String>>,
    agy: Option<&Path>,
    codex: Option<&Path>,
    claude: impl Future<Output = Result<Option<Vec<AccountLimits>>, String>>,
    cached: Option<&LimitsSnapshot>,
    now: i64,
) -> LimitsRefresh {
    let (gateway, antigravity, codex, claude) =
        tokio::join!(gateway, fetch_antigravity(agy, now), fetch_codex(codex, now), claude);
    let mut snapshot = cached.cloned().unwrap_or_else(|| LimitsSnapshot { fetched_at: now, accounts: Vec::new() });
    let mut errors = Vec::new();
    let mut refreshed = false;
    for (source, name, result) in [
        (LimitsSource::Gateway, "gateway", gateway.map(Some)),
        (LimitsSource::Antigravity, "antigravity", antigravity),
        (LimitsSource::Cli, "codex", codex),
        (LimitsSource::Cli, CLAUDE_CODE_PROVIDER, claude),
    ] {
        match result {
            Ok(Some(accounts)) => {
                if source == LimitsSource::Gateway && lost_gateway_reports(&snapshot, &accounts) {
                    errors.push("gateway: no limits reported; showing stale limits. Check /login".into());
                    continue;
                }
                refreshed = true;
                snapshot.accounts.retain(|account| {
                    account.source != source || (source == LimitsSource::Cli && account.provider != name)
                });
                snapshot.accounts.extend(accounts);
            }
            Ok(None) => {}
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    if refreshed {
        snapshot.fetched_at = now;
        let home = profile_home.to_owned();
        let to_save = snapshot.clone();
        match tokio::task::spawn_blocking(move || save_limits(&home, &to_save)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => errors.push(e),
            Err(e) => errors.push(format!("save limits: {e}")),
        }
    }
    LimitsRefresh {
        snapshot: (refreshed || cached.is_some()).then_some(snapshot),
        limits_error: (!errors.is_empty()).then(|| errors.join("; ")),
    }
}

// A gateway with no logins and one whose last login expired both return an empty reports array.
fn lost_gateway_reports(cached: &LimitsSnapshot, accounts: &[AccountLimits]) -> bool {
    accounts.iter().all(|a| a.limits.is_empty())
        && cached.accounts.iter().any(|a| a.source == LimitsSource::Gateway && !a.limits.is_empty())
}

pub(super) async fn fetch_gateway(
    endpoint: impl Future<Output = Result<(String, String), String>>,
    now: i64,
) -> Result<Vec<AccountLimits>, String> {
    let (url, token) = tokio::time::timeout(ENDPOINT_TIMEOUT, endpoint)
        .await
        .map_err(|_| "endpoint lookup timed out".to_string())??;
    mu_provider::net::install_crypto();
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(http_error)?;
    let mut response = client
        .get(format!("{}/v1/usage", url.trim_end_matches('/')))
        .bearer_auth(token)
        .send()
        .await
        .map_err(http_error)?;
    if !response.status().is_success() {
        return Err(format!("usage request returned HTTP {}", response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_error)? {
        if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
            return Err("usage response too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    parse_gateway(&body, now)
}

fn http_error(error: reqwest::Error) -> String {
    if error.is_timeout() { "usage request timed out".into() } else { error.without_url().to_string() }
}

async fn fetch_antigravity(agy: Option<&Path>, now: i64) -> Result<Option<Vec<AccountLimits>>, String> {
    use mu_antigravity::usage::{self, Group};

    let Some(agy) = agy else { return Ok(None) };
    let Some(buckets) = usage::fetch_all(agy).await.map_err(|e| e.to_string())? else { return Ok(None) };
    let limits = buckets
        .into_iter()
        .map(|(group, bucket)| {
            let tier = group.id();
            let group_label = match group {
                Group::Gemini => "Gemini Models",
                Group::ThirdParty => "Claude and GPT models",
            };
            let duration_ms = match bucket.window.as_str() {
                "5h" => Some(18_000_000),
                "weekly" => Some(604_800_000),
                _ => None,
            };
            UsageLimit {
                id: format!("{tier}-{}", bucket.window),
                label: group_label.into(),
                window_label: Some(bucket.window.clone()),
                window_id: Some(bucket.window),
                duration_ms,
                resets_at: bucket.resets_at.and_then(|s| s.checked_mul(1000)),
                tier: Some(tier.into()),
                model_id: None,
                shared: Some(true),
                shared_group: None,
                used_fraction: Some(1.0 - bucket.remaining_fraction),
                status: None,
            }
        })
        .collect();
    Ok(Some(vec![AccountLimits {
        identity: None,
        source: LimitsSource::Antigravity,
        fetched_at: now,
        provider: "antigravity".into(),
        account_label: None,
        plan: None,
        limits,
    }]))
}

async fn fetch_codex(codex: Option<&Path>, now: i64) -> Result<Option<Vec<AccountLimits>>, String> {
    let Some(codex) = codex else { return Ok(None) };
    let Some(report) = mu_codex::usage::fetch(codex).await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let limits = report
        .buckets
        .into_iter()
        .map(|bucket| {
            let duration_ms = match bucket.window.as_str() {
                "5h" => Some(18_000_000),
                "weekly" => Some(604_800_000),
                _ => None,
            };
            UsageLimit {
                id: format!("codex-{}", bucket.window),
                label: "Codex".into(),
                window_label: Some(bucket.window.clone()),
                window_id: Some(bucket.window),
                duration_ms,
                resets_at: bucket.resets_at.and_then(|s| s.checked_mul(1000)),
                tier: None,
                model_id: None,
                shared: Some(true),
                shared_group: None,
                used_fraction: Some(bucket.used_percent / 100.0),
                status: None,
            }
        })
        .collect();
    let identity = report
        .email
        .as_ref()
        .map(|e| AccountKey { provider: "codex".into(), id: AccountId::Email(e.clone()) })
        .or_else(|| {
            report
                .account_id
                .as_ref()
                .map(|a| AccountKey { provider: "codex".into(), id: AccountId::Account(a.clone()) })
        });
    Ok(Some(vec![AccountLimits {
        identity,
        source: LimitsSource::Cli,
        fetched_at: now,
        provider: "codex".into(),
        account_label: report.email,
        plan: report.plan_type,
        limits,
    }]))
}

pub(super) async fn fetch_claude_code(
    profile_home: &Path,
    enabled: bool,
    command: Option<&str>,
    config_dir: Option<&Path>,
    now: i64,
) -> Result<Option<Vec<AccountLimits>>, String> {
    if !enabled {
        return Ok(Some(Vec::new()));
    }
    let home = profile_home.to_owned();
    let command = command.map(str::to_owned);
    let command = tokio::task::spawn_blocking(move || mu_claude::resolve_command(command.as_deref(), &home))
        .await
        .map_err(|e| e.to_string())?;
    let Some(command) = command else { return Ok(None) };
    let Some(report) = mu_claude::usage::fetch(&command, config_dir).await.map_err(|e| e.to_string())? else {
        return Ok(Some(Vec::new()));
    };
    let limits = report
        .buckets
        .into_iter()
        .map(|bucket| {
            let duration_ms = match bucket.window.as_str() {
                "5h" => Some(18_000_000),
                "weekly" => Some(604_800_000),
                _ => None,
            };
            let id = format!("{CLAUDE_CODE_PROVIDER}-{}", bucket.window);
            let (id, label) = match &bucket.model {
                Some(model) => (format!("{id}-{}", model.to_ascii_lowercase()), format!("Claude Code ({model})")),
                None => (id, "Claude Code".into()),
            };
            UsageLimit {
                id,
                label,
                window_label: Some(bucket.window.clone()),
                window_id: Some(bucket.window),
                duration_ms,
                resets_at: bucket.resets_at.and_then(|s| s.checked_mul(1000)),
                shared: Some(bucket.model.is_none()),
                tier: bucket.model,
                model_id: None,
                shared_group: None,
                used_fraction: Some(bucket.used_percent / 100.0),
                status: None,
            }
        })
        .collect();
    let identity = report.email.as_ref().map(|email| AccountKey {
        provider: CLAUDE_CODE_PROVIDER.into(),
        id: AccountId::Email(email.to_ascii_lowercase()),
    });
    Ok(Some(vec![AccountLimits {
        identity,
        source: LimitsSource::Cli,
        fetched_at: now,
        provider: CLAUDE_CODE_PROVIDER.into(),
        account_label: report.email,
        plan: report.plan,
        limits,
    }]))
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn string(value: &Value) -> Option<String> {
    text(value).map(str::to_owned)
}

fn parse_gateway(body: &[u8], now: i64) -> Result<Vec<AccountLimits>, String> {
    let value: Value = serde_json::from_slice(body).map_err(|e| format!("invalid usage JSON: {e}"))?;
    let reports = value["reports"].as_array().ok_or("usage response has no reports array")?;
    let fallback_time = value["generatedAt"].as_i64().unwrap_or(now);
    let accounts: Vec<_> = reports.iter().filter_map(|report| parse_account(report, fallback_time)).collect();
    if accounts.is_empty() && !reports.is_empty() {
        return Err("usage response has no identifiable providers".into());
    }
    Ok(accounts)
}

fn parse_account(report: &Value, fallback_time: i64) -> Option<AccountLimits> {
    let provider = string(&report["provider"])?;
    let metadata = &report["metadata"];
    let email = text(&metadata["email"]);
    let account_id = text(&metadata["accountId"]).or_else(|| text(&metadata["account_id"]));
    let org_id = text(&metadata["orgId"]);
    let identity = if let Some(email) = email {
        Some(AccountId::Email(email.to_ascii_lowercase()))
    } else if let Some(account) = account_id {
        Some(AccountId::Account(account.into()))
    } else {
        org_id.map(|org| AccountId::Organization(org.into()))
    }
    .map(|id| AccountKey { provider: provider.clone(), id });
    Some(AccountLimits {
        identity,
        source: LimitsSource::Gateway,
        fetched_at: report["fetchedAt"].as_i64().unwrap_or(fallback_time),
        provider,
        account_label: email.or(account_id).or(org_id).map(str::to_owned),
        plan: string(&metadata["subscriptionPlan"]).or_else(|| string(&metadata["planType"])),
        limits: report["limits"].as_array().into_iter().flatten().filter_map(parse_limit).collect(),
    })
}

fn parse_limit(limit: &Value) -> Option<UsageLimit> {
    let window = &limit["window"];
    let scope = &limit["scope"];
    let window_id = string(&window["id"]).or_else(|| string(&scope["windowId"]));
    let window_label = string(&window["label"]);
    let id = string(&limit["id"]).or_else(|| window_id.clone())?;
    let label = string(&limit["label"]).or_else(|| window_label.clone()).unwrap_or_else(|| id.clone());
    Some(UsageLimit {
        id,
        label,
        window_id,
        window_label,
        duration_ms: window["durationMs"].as_i64(),
        resets_at: window["resetsAt"].as_i64(),
        tier: string(&scope["tier"]),
        model_id: string(&scope["modelId"]),
        shared: scope["shared"].as_bool(),
        shared_group: string(&scope["sharedGroup"]),
        used_fraction: used_fraction(&limit["amount"]),
        status: string(&limit["status"]),
    })
}

fn used_fraction(amount: &Value) -> Option<f64> {
    let used = amount["used"].as_f64();
    let limit = amount["limit"].as_f64().filter(|n| *n > 0.0);
    let percent = amount["unit"].as_str() == Some("percent");
    amount["usedFraction"]
        .as_f64()
        .or_else(|| used.zip(limit).map(|(used, limit)| used / limit).filter(|f| f.is_finite()))
        .or_else(|| used.filter(|_| percent).map(|used| used / 100.0))
        .or_else(|| amount["remainingFraction"].as_f64().map(|remaining| 1.0 - remaining))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const NOW: i64 = 1_798_000_000_000;
    const GATEWAY: &[u8] = br#"{
      "generatedAt": 1797999999999,
      "reports": [
        {"provider":"anthropic","fetchedAt":1797999700000,
         "metadata":{"email":" Ada@example.com ","accountId":"user-a","orgId":"org-1","subscriptionPlan":"Max 20x"},
         "limits":[
           {"id":"anthropic:5h","label":"Claude 5 Hour","scope":{"provider":"anthropic","shared":true},
            "window":{"id":"5h","label":"5 Hour","durationMs":18000000,"resetsAt":1798002000000},
            "amount":{"usedFraction":0.25,"used":60,"limit":100,"remainingFraction":0.1,"unit":"percent"}},
           {"id":"anthropic:7d:sonnet","label":"Claude 7 Day (Sonnet)","scope":{"tier":"sonnet"},
            "window":{"id":"7d"},"amount":{"used":3,"limit":2,"unit":"requests","remainingFraction":0.9}},
           {"id":"anthropic:7d","scope":{"windowId":"7d","shared":true},"amount":{"used":50,"unit":"percent"}},
           {"id":"extra-usage","amount":{"unit":"usd"},"status":"unknown"},
           {"window":{},"amount":{"usedFraction":0.5}}
         ]},
        {"provider":"anthropic","metadata":{"email":"ada@example.com","orgId":"org-2"},"limits":[]},
        {"provider":"openai-codex","metadata":{"accountId":"acct-1","orgId":"org-3","planType":"pro"},
         "limits":[{"id":"openai-codex:5h:spark","scope":{"tier":"spark","modelId":"gpt-5.3-codex-spark"},
                    "window":{"id":"5h"},"amount":{"remainingFraction":0.875,"unit":"unknown"}}]},
        {"provider":"openai-codex","metadata":{"email":" ","orgId":"org-4"},
         "limits":[{"id":"retry-after:gpt-5.3-codex-spark","label":"gpt-5.3-codex-spark",
                    "scope":{"modelId":"gpt-5.3-codex-spark"},"window":{"id":"retry-after","label":"Retry-after","resetsAt":1798000009234},
                    "amount":{"usedFraction":1,"unit":"unknown"},"status":"exhausted"}]},
        {"provider":"openai-codex"}, {"provider":"openai-codex","metadata":null,"limits":null}, {}
      ]
    }"#;

    #[test]
    fn parses_all_accounts_and_limit_scopes() {
        let accounts = parse_gateway(GATEWAY, NOW).unwrap();
        assert_eq!(accounts.len(), 6);
        let claude = &accounts[0];
        let key = claude.identity.as_ref().unwrap();
        assert_eq!(key.id, AccountId::Email("ada@example.com".into()));
        assert_eq!(claude.identity, accounts[1].identity);
        assert_eq!(claude.account_label.as_deref(), Some("Ada@example.com"));
        assert_eq!(claude.plan.as_deref(), Some("Max 20x"));
        assert_eq!(claude.fetched_at, 1_797_999_700_000);
        assert_eq!(claude.limits.len(), 4);
        assert_eq!(claude.limits[0].used_fraction, Some(0.25));
        assert_eq!(claude.limits[0].resets_at, Some(1_798_002_000_000));
        assert_eq!(claude.limits[1].tier.as_deref(), Some("sonnet"));
        assert_eq!(claude.limits[1].used_fraction, Some(1.5));
        assert_eq!(claude.limits[2].window_id.as_deref(), Some("7d"));
        assert_eq!(claude.limits[2].used_fraction, Some(0.5));
        assert_eq!(claude.limits[3].used_fraction, None);
        assert_eq!(claude.limits[3].resets_at, None);
        assert_eq!(claude.limits[3].window_id, None);
        let codex = &accounts[2];
        assert_eq!(codex.identity.as_ref().unwrap().id, AccountId::Account("acct-1".into()));
        assert_eq!(codex.plan.as_deref(), Some("pro"));
        assert_eq!(codex.limits[0].model_id.as_deref(), Some("gpt-5.3-codex-spark"));
        assert_eq!(codex.limits[0].used_fraction, Some(0.125));
        let blocked = &accounts[3];
        assert_eq!(blocked.identity.as_ref().unwrap().id, AccountId::Organization("org-4".into()));
        assert_eq!(blocked.fetched_at, NOW - 1);
        assert_eq!(blocked.limits[0].window_id.as_deref(), Some("retry-after"));
        assert_eq!(blocked.limits[0].resets_at, Some(NOW + 9234));
        assert_eq!(blocked.limits[0].status.as_deref(), Some("exhausted"));
        assert!(accounts[4..].iter().all(|a| a.identity.is_none() && a.limits.is_empty()));
    }

    #[tokio::test]
    async fn empty_gateway_is_only_stale_after_gateway_limits() {
        let home = mu_testutil::tmp();
        let empty = || async { parse_gateway(br#"{"reports":[]}"#, NOW) };
        let skipped = || async { Ok(None) };
        let cached = LimitsSnapshot { fetched_at: NOW, accounts: parse_gateway(GATEWAY, NOW).unwrap() };
        let lost = refresh_limits(home.path(), empty(), None, None, skipped(), Some(&cached), NOW + 1).await;
        assert!(lost.limits_error.unwrap().contains("stale"));
        assert_eq!(lost.snapshot.as_ref(), Some(&cached));
        let blank = parse_gateway(br#"{"reports":[{"provider":"anthropic","limits":[]}]}"#, NOW).unwrap();
        assert!(lost_gateway_reports(&cached, &blank));

        let unused = refresh_limits(home.path(), empty(), None, None, skipped(), None, NOW + 1).await;
        assert_eq!(unused.limits_error, None);
        assert!(unused.snapshot.unwrap().accounts.is_empty());
    }

    #[test]
    fn loads_absent_private_replaced_and_corrupt_snapshots() {
        let home = mu_testutil::tmp();
        assert_eq!(load_limits(home.path()).unwrap(), None);
        let mut snapshot = LimitsSnapshot { fetched_at: NOW, accounts: parse_gateway(GATEWAY, NOW).unwrap() };
        save_limits(home.path(), &snapshot).unwrap();
        assert_eq!(load_limits(home.path()).unwrap().as_ref(), Some(&snapshot));
        let path = home.path().join(CACHE_PATH);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        snapshot.fetched_at += 1;
        snapshot.accounts.truncate(5);
        save_limits(home.path(), &snapshot).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(load_limits(home.path()).unwrap().as_ref(), Some(&snapshot));
        std::fs::write(&path, b"{").unwrap();
        assert!(load_limits(home.path()).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn failed_gateway_and_missing_agy_keep_cache() {
        let home = mu_testutil::tmp();
        let cached = LimitsSnapshot { fetched_at: NOW, accounts: parse_gateway(GATEWAY, NOW).unwrap() };
        save_limits(home.path(), &cached).unwrap();
        let missing = home.path().join("missing-agy");
        let result = refresh_limits(
            home.path(),
            async { Err("not running".into()) },
            Some(&missing),
            None,
            std::future::ready(Ok(None)),
            Some(&cached),
            NOW + 1,
        )
        .await;
        assert_eq!(result.limits_error.as_deref(), Some("gateway: not running"));
        assert_eq!(result.snapshot.as_ref(), Some(&cached));
        assert_eq!(load_limits(home.path()).unwrap().as_ref(), Some(&cached));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn successful_agy_is_persisted_despite_failed_gateway() {
        let home = mu_testutil::tmp();
        let agy = home.path().join("agy");
        mu_testutil::write_executable(
            &agy,
            br#"#!/bin/sh
[ "$1" = usage ] && [ "$2" = --json ] || exit 1
printf '%s\n' '{"command":{"data":{"groups":[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.25,"reset_time":"2026-12-13T16:21:37Z"}]},{"buckets":[{"id":"3p-5h","window":"5h","remaining_fraction":0.5}]}]}}}'
"#,
        );
        let cached = LimitsSnapshot { fetched_at: NOW, accounts: parse_gateway(GATEWAY, NOW).unwrap() };
        let result = refresh_limits(
            home.path(),
            async { Err("not running".into()) },
            Some(&agy),
            None,
            std::future::ready(Ok(None)),
            Some(&cached),
            NOW + 1,
        )
        .await;
        assert_eq!(result.limits_error.as_deref(), Some("gateway: not running"));
        let snapshot = result.snapshot.unwrap();
        assert_eq!(snapshot.fetched_at, NOW + 1);
        let (agy, gateway) = snapshot.accounts.split_last().unwrap();
        assert_eq!(gateway, cached.accounts.as_slice());
        assert_eq!(agy.source, LimitsSource::Antigravity);
        assert_eq!(agy.fetched_at, NOW + 1);
        assert_eq!(agy.limits.len(), 2);
        assert_eq!(agy.limits[0].resets_at, Some(1_797_178_897_000));
        assert_eq!(agy.limits[1].used_fraction, Some(0.5));
        assert_eq!(load_limits(home.path()).unwrap(), Some(snapshot));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn refresh_limits_fetches_codex_rate_limits() {
        let home = mu_testutil::tmp();
        let codex = home.path().join("codex");
        let script = r#"#!/usr/bin/env python3
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    meth = m.get("method")
    rid = m.get("id")
    if meth == "initialize":
        print(json.dumps({"id": rid, "result": {"userAgent": "mu/0.177.4"}}), flush=True)
    elif meth == "account/read":
        print(json.dumps({"id": rid, "result": {"account": {"type": "chatgpt", "email": "dev@example.com", "planType": "pro"}, "requiresOpenaiAuth": True}}), flush=True)
    elif meth == "account/rateLimits/read":
        print(json.dumps({"id": rid, "result": {"accountId": "acct-1", "rateLimits": {"limitId": "codex", "planType": "pro", "primary": {"usedPercent": 40, "windowDurationMins": 300, "resetsAt": 1800000000}, "secondary": {"usedPercent": 15, "windowDurationMins": 10080, "resetsAt": 1800500000}}}}), flush=True)
"#;
        mu_testutil::write_executable(&codex, script);
        let result = refresh_limits(
            home.path(),
            async { Err("not running".into()) },
            None,
            Some(&codex),
            std::future::ready(Ok(None)),
            None,
            NOW + 1,
        )
        .await;
        let snapshot = result.snapshot.expect("codex limits snapshot");
        let row = snapshot.accounts.iter().find(|a| a.provider == "codex").expect("codex row");
        assert_eq!(row.source, LimitsSource::Cli);
        assert_eq!(row.account_label.as_deref(), Some("dev@example.com"));
        assert_eq!(row.plan.as_deref(), Some("pro"));
        assert_eq!(row.limits.len(), 2);
        assert_eq!(row.limits[0].window_label.as_deref(), Some("5h"));
        assert!((row.limits[0].used_fraction.unwrap() - 0.4).abs() < 1e-9);
        assert_eq!(row.limits[1].window_label.as_deref(), Some("weekly"));
        assert!((row.limits[1].used_fraction.unwrap() - 0.15).abs() < 1e-9);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn refresh_limits_replaces_claude_code_but_preserves_codex() {
        let home = mu_testutil::tmp();
        let config_dir = home.path().join("claude-profile");
        std::fs::create_dir(&config_dir).unwrap();
        std::fs::write(config_dir.join("usage-fixture"), b"").unwrap();
        mu_testutil::write_executable(
            home.path().join("fake-claude"),
            r#"#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
config = Path(os.environ["CLAUDE_CONFIG_DIR"])
assert (config / "usage-fixture").is_file()
initialized = False
for line in sys.stdin:
    m = json.loads(line)
    assert m["type"] == "control_request"
    subtype = m["request"]["subtype"]
    if subtype == "initialize":
        initialized = True
        result = {"models": [], "account": {"email": "Dev@example.com"}}
    elif subtype == "get_usage" and initialized and (config / "unavailable").is_file():
        result = {"rate_limits_available": False}
    else:
        assert initialized and subtype == "get_usage"
        result = {"subscription_type": "pro", "rate_limits_available": True, "rate_limits": {
            "five_hour": {"utilization": 100, "utilization_precise": 100, "resets_at": "2026-12-13T16:21:37Z"},
            "seven_day": {"utilization": 55, "utilization_precise": 54.6},
            "seven_day_opus": {"utilization": 15, "utilization_precise": 15},
            "seven_day_sonnet": None,
        }}
    print(json.dumps({"type": "control_response", "response": {"subtype": "success",
          "request_id": m["request_id"], "response": result}}), flush=True)
"#,
        );
        let cli = |provider: &str| AccountLimits {
            identity: None,
            source: LimitsSource::Cli,
            fetched_at: NOW,
            provider: provider.into(),
            account_label: None,
            plan: None,
            limits: Vec::new(),
        };
        let cached = LimitsSnapshot { fetched_at: NOW, accounts: vec![cli("codex"), cli(CLAUDE_CODE_PROVIDER)] };
        let result = refresh_limits(
            home.path(),
            async { Err("not running".into()) },
            None,
            None,
            fetch_claude_code(home.path(), true, Some("./fake-claude"), Some(&config_dir), NOW + 1),
            Some(&cached),
            NOW + 1,
        )
        .await;
        assert_eq!(result.limits_error.as_deref(), Some("gateway: not running"));
        let snapshot = result.snapshot.expect("Claude Code limits snapshot");
        assert_eq!(snapshot.fetched_at, NOW + 1);
        let (row, carried) = snapshot.accounts.split_last().unwrap();
        assert_eq!(carried, &cached.accounts[..1]);
        assert_eq!(row.source, LimitsSource::Cli);
        assert_eq!(row.provider, CLAUDE_CODE_PROVIDER);
        assert_eq!(row.account_label.as_deref(), Some("Dev@example.com"));
        assert_eq!(row.identity.as_ref().unwrap().id, AccountId::Email("dev@example.com".into()));
        assert_eq!(row.plan.as_deref(), Some("pro"));
        assert_eq!(serde_json::to_value(row).unwrap()["source"], "codex");
        assert_eq!(row.limits.len(), 3);
        let five_hour = row.limits.iter().find(|limit| limit.window_id.as_deref() == Some("5h")).unwrap();
        assert_eq!(five_hour.used_fraction, Some(1.0));
        assert_eq!(five_hour.duration_ms, Some(18_000_000));
        assert_eq!(five_hour.resets_at, Some(1_797_178_897_000));
        let weekly = row
            .limits
            .iter()
            .find(|limit| limit.shared == Some(true) && limit.window_id.as_deref() == Some("weekly"))
            .unwrap();
        let opus = row.limits.iter().find(|limit| limit.tier.as_deref() == Some("Opus")).unwrap();
        assert_eq!(opus.label, "Claude Code (Opus)");
        assert_eq!(opus.window_id.as_deref(), Some("weekly"));
        assert_eq!(opus.duration_ms, Some(604_800_000));
        assert_eq!(opus.shared, Some(false));
        assert_ne!(weekly.id, opus.id);
        assert!((weekly.used_fraction.unwrap() - 0.546).abs() < 1e-9);
        assert_eq!(opus.used_fraction, Some(0.15));
        assert_eq!(load_limits(home.path()).unwrap().as_ref(), Some(&snapshot));

        std::fs::write(config_dir.join("unavailable"), b"").unwrap();
        for enabled in [false, true] {
            let result = refresh_limits(
                home.path(),
                async { Ok(vec![]) },
                None,
                None,
                fetch_claude_code(home.path(), enabled, Some("./fake-claude"), Some(&config_dir), NOW + 2),
                Some(&snapshot),
                NOW + 2,
            )
            .await;
            assert_eq!(result.limits_error, None);
            let cleared = result.snapshot.unwrap();
            assert_eq!(cleared.accounts, cached.accounts[..1]);
            assert_eq!(load_limits(home.path()).unwrap(), Some(cleared));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn disabled_or_missing_claude_code_skips_fetch() {
        let home = mu_testutil::tmp();
        mu_testutil::write_executable(home.path().join("fake-claude"), "#!/bin/sh\ntouch \"$0.ran\"\nexit 1\n");
        assert_eq!(
            fetch_claude_code(home.path(), false, Some("./fake-claude"), None, NOW).await.unwrap(),
            Some(Vec::new())
        );
        assert!(!home.path().join("fake-claude.ran").exists());
        assert!(fetch_claude_code(home.path(), true, Some("./missing-claude"), None, NOW).await.unwrap().is_none());
    }
}
