//! Profile-wide usage, independent of any active session.

mod limits;
pub mod remote;
mod stats;
pub mod view;

pub use limits::{AccountId, AccountKey, AccountLimits, LimitsSnapshot, LimitsSource, UsageLimit};
pub use mu_common::usage::AntigravityGroup;
pub use stats::{UsageBucket, UsageModel, UsageRange, UsageStats, UsageStatsBuilder, UsageTotals};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const USAGE: &str = "usage";
pub const USAGE_WIRE: u32 = 32;

pub fn wire_error(call: &str, wire: u32) -> Option<String> {
    (call == USAGE && wire < USAGE_WIRE).then(|| format!("usage requires wire {USAGE_WIRE} (negotiated {wire})"))
}

/// With `refresh_limits: false`, the call reads cached limits without contacting providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageArgs {
    pub range: UsageRange,
    #[serde(default)]
    pub refresh_limits: bool,
    #[serde(default)]
    pub limits_only: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageReply {
    pub stats: UsageStats,
    pub limits: Option<LimitsSnapshot>,
    pub limits_error: Option<String>,
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergedUsage {
    pub stats: UsageStats,
    pub limits: Option<LimitsSnapshot>,
    pub limits_errors: Vec<(String, String)>,
}

/// Merge replies for the same range. Accounts without a known identity are kept separate, except
/// `LimitsSource::Antigravity` rows whose reported quotas match across hosts (freshest wins); differing
/// unidentified Antigravity rows are kept separate and labelled by host.
pub fn merge_usage(replies: impl IntoIterator<Item = UsageReply>) -> MergedUsage {
    let mut merged = MergedUsage::default();
    let mut seen: HashMap<AccountKey, usize> = HashMap::new();
    let mut agy_unidentified: Vec<(usize, String)> = Vec::new();
    merged.stats = stats::merge_stats(replies.into_iter().map(|reply| {
        let host = reply.host;
        if let Some(error) = reply.limits_error {
            merged.limits_errors.push((host.clone(), error));
        }
        if let Some(snapshot) = reply.limits {
            let limits = merged
                .limits
                .get_or_insert_with(|| LimitsSnapshot { fetched_at: snapshot.fetched_at, accounts: Vec::new() });
            limits.fetched_at = limits.fetched_at.max(snapshot.fetched_at);
            for account in snapshot.accounts {
                if let Some(key) = &account.identity {
                    let index = *seen.entry(key.clone()).or_insert(limits.accounts.len());
                    if let Some(prior) = limits.accounts.get_mut(index) {
                        if prior.fetched_at < account.fetched_at {
                            *prior = account;
                        }
                        continue;
                    }
                } else if account.source == LimitsSource::Antigravity {
                    if let Some((idx, entry_host)) = agy_unidentified
                        .iter_mut()
                        .find(|(idx, _)| antigravity_quotas_match(&limits.accounts[*idx], &account))
                    {
                        if limits.accounts[*idx].fetched_at < account.fetched_at {
                            limits.accounts[*idx] = account;
                            *entry_host = host.clone();
                        }
                        continue;
                    }
                    agy_unidentified.push((limits.accounts.len(), host.clone()));
                }
                limits.accounts.push(account);
            }
        }
        reply.stats
    }));
    if agy_unidentified.len() > 1
        && let Some(limits) = merged.limits.as_mut()
    {
        for (idx, host) in agy_unidentified {
            if !host.is_empty() && limits.accounts[idx].account_label.is_none() {
                limits.accounts[idx].account_label = Some(host);
            }
        }
    }
    merged
}

fn antigravity_quotas_match(a: &AccountLimits, b: &AccountLimits) -> bool {
    if a.limits.len() != b.limits.len() {
        return false;
    }
    let mut left: Vec<_> = a.limits.iter().collect();
    let mut right: Vec<_> = b.limits.iter().collect();
    left.sort_by(|x, y| x.id.cmp(&y.id));
    right.sort_by(|x, y| x.id.cmp(&y.id));
    left.into_iter().zip(right).all(|(x, y)| {
        x.id == y.id
            && match (x.resets_at, y.resets_at) {
                (Some(ta), Some(tb)) => ta.abs_diff(tb) <= 5_000,
                (None, None) => match (x.used_fraction, y.used_fraction) {
                    (Some(fa), Some(fb)) => (fa - fb).abs() <= 1e-6,
                    (None, None) => true,
                    _ => false,
                },
                _ => false,
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_sums_stats_and_keeps_the_freshest_identifiable_account() {
        let identity = AccountKey { provider: "anthropic".into(), id: AccountId::Account("acct".into()) };
        let account = |id, time, plan: &str| AccountLimits {
            identity: id,
            source: LimitsSource::Gateway,
            fetched_at: time,
            provider: "anthropic".into(),
            account_label: None,
            plan: Some(plan.into()),
            limits: Vec::new(),
        };
        let reply = |host: &str, time, rows, error| UsageReply {
            stats: UsageStats {
                totals: UsageTotals { replies: 1, cost: 0.25, ..Default::default() },
                ..Default::default()
            },
            limits: Some(LimitsSnapshot { fetched_at: time, accounts: rows }),
            limits_error: error,
            host: host.into(),
        };
        let merged = merge_usage([
            reply(
                "a",
                500,
                vec![account(Some(identity.clone()), 10, "old"), account(None, 30, "unknown")],
                Some("stale".into()),
            ),
            reply("b", 300, vec![account(Some(identity.clone()), 20, "new"), account(None, 40, "unknown")], None),
            reply("c", 400, vec![account(Some(identity), 15, "older")], None),
        ]);
        assert_eq!(merged.stats.totals.replies, 3);
        assert_eq!(merged.stats.totals.cost, 0.75);
        let limits = merged.limits.unwrap();
        assert_eq!(limits.fetched_at, 500);
        assert_eq!(limits.accounts.len(), 3);
        assert_eq!(limits.accounts[0].plan.as_deref(), Some("new"));
        assert_eq!(merged.limits_errors, vec![("a".into(), "stale".into())]);
    }

    fn agy_limit(id: &str, used: f64, resets_at: Option<i64>) -> UsageLimit {
        UsageLimit {
            id: id.into(),
            label: id.into(),
            window_id: None,
            window_label: None,
            duration_ms: None,
            resets_at,
            tier: None,
            model_id: None,
            shared: Some(true),
            shared_group: None,
            used_fraction: Some(used),
            status: None,
        }
    }

    fn agy_reply(host: &str, fetched_at: i64, limits: Vec<UsageLimit>) -> UsageReply {
        UsageReply {
            stats: UsageStats::default(),
            limits: Some(LimitsSnapshot {
                fetched_at,
                accounts: vec![AccountLimits {
                    identity: None,
                    source: LimitsSource::Antigravity,
                    fetched_at,
                    provider: "antigravity".into(),
                    account_label: None,
                    plan: None,
                    limits,
                }],
            }),
            limits_error: None,
            host: host.into(),
        }
    }

    #[test]
    fn merge_deduplicates_matching_antigravity_quotas_and_keeps_freshest() {
        let merged = merge_usage([
            agy_reply(
                "mac",
                100,
                vec![agy_limit("gemini-weekly", 0.28, Some(1_000_000)), agy_limit("3p-5h", 0.0, None)],
            ),
            agy_reply(
                "dev-vm",
                200,
                vec![agy_limit("gemini-weekly", 0.30, Some(1_001_000)), agy_limit("3p-5h", 0.0, None)],
            ),
        ]);
        let limits = merged.limits.unwrap();
        assert_eq!(limits.accounts.len(), 1);
        assert_eq!(limits.accounts[0].fetched_at, 200);
        assert_eq!(limits.accounts[0].limits[0].used_fraction, Some(0.30));
        assert_eq!(limits.accounts[0].account_label, None);
    }

    #[test]
    fn merge_keeps_differing_antigravity_quotas_and_labels_by_host() {
        let merged = merge_usage([
            agy_reply("mac", 100, vec![agy_limit("gemini-weekly", 0.30, Some(1_000_000))]),
            agy_reply("dev-vm", 200, vec![agy_limit("gemini-weekly", 0.10, Some(9_000_000))]),
        ]);
        let limits = merged.limits.unwrap();
        assert_eq!(limits.accounts.len(), 2);
        assert_eq!(limits.accounts[0].account_label.as_deref(), Some("mac"));
        assert_eq!(limits.accounts[1].account_label.as_deref(), Some("dev-vm"));
    }
}
