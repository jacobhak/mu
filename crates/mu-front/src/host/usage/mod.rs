//! Profile-wide usage, independent of any active session.

mod limits;
pub mod remote;
mod stats;
pub mod view;

pub use limits::{AccountId, AccountKey, AccountLimits, LimitsSnapshot, LimitsSource, UsageLimit};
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

/// Merge replies for the same range. Accounts without a known identity are kept separate.
pub fn merge_usage(replies: impl IntoIterator<Item = UsageReply>) -> MergedUsage {
    let mut merged = MergedUsage::default();
    let mut seen: HashMap<AccountKey, usize> = HashMap::new();
    merged.stats = stats::merge_stats(replies.into_iter().map(|reply| {
        if let Some(error) = reply.limits_error {
            merged.limits_errors.push((reply.host, error));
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
                }
                limits.accounts.push(account);
            }
        }
        reply.stats
    }));
    merged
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
}
