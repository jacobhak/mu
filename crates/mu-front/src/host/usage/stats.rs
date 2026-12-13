use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsageRange {
    #[serde(rename = "24h")]
    Hours24,
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "30d")]
    Days30,
    #[serde(rename = "90d")]
    Days90,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    pub replies: u64,
    /// Replies with tokens but no recorded or estimated price.
    #[serde(default)]
    pub unpriced_replies: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// USD.
    pub cost: f64,
}

impl UsageTotals {
    /// Fraction of prompt tokens read from cache; None when no prompt tokens were recorded.
    pub fn cache_hit_rate(&self) -> Option<f64> {
        let prompt = self.input as f64 + self.cache_read as f64;
        (prompt > 0.0).then_some(self.cache_read as f64 / prompt)
    }

    pub fn accumulate(&mut self, other: Self) {
        self.replies = self.replies.saturating_add(other.replies);
        self.unpriced_replies = self.unpriced_replies.saturating_add(other.unpriced_replies);
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.cost = (self.cost + other.cost).clamp(-f64::MAX, f64::MAX);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageModel {
    pub provider: String,
    /// Full model ID as used for pricing.
    pub model: String,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageBucket {
    /// UTC bucket start, in Unix milliseconds.
    pub start: i64,
    pub totals: UsageTotals,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageStats {
    pub totals: UsageTotals,
    pub providers: BTreeMap<String, UsageTotals>,
    pub models: Vec<UsageModel>,
    /// Chronological, with empty buckets omitted.
    pub buckets: Vec<UsageBucket>,
}

impl UsageStats {
    pub fn cache_hit_rate(&self) -> Option<f64> {
        self.totals.cache_hit_rate()
    }
}

#[derive(Default)]
pub struct UsageStatsBuilder {
    totals: UsageTotals,
    providers: BTreeMap<String, UsageTotals>,
    models: BTreeMap<(String, String), UsageTotals>,
    buckets: BTreeMap<i64, UsageTotals>,
}

impl UsageStatsBuilder {
    pub fn record(&mut self, provider: &str, model: &str, bucket: i64, totals: UsageTotals) {
        self.totals.accumulate(totals);
        self.providers.entry(provider.to_owned()).or_default().accumulate(totals);
        self.models.entry((provider.to_owned(), model.to_owned())).or_default().accumulate(totals);
        self.buckets.entry(bucket).or_default().accumulate(totals);
    }

    pub fn finish(self) -> UsageStats {
        UsageStats {
            totals: self.totals,
            providers: self.providers,
            models: self
                .models
                .into_iter()
                .map(|((provider, model), totals)| UsageModel { provider, model, totals })
                .collect(),
            buckets: self.buckets.into_iter().map(|(start, totals)| UsageBucket { start, totals }).collect(),
        }
    }
}

/// Inputs must use the same range so their UTC buckets have the same width.
pub(super) fn merge_stats(stats: impl IntoIterator<Item = UsageStats>) -> UsageStats {
    let mut merged = UsageStatsBuilder::default();
    for stats in stats {
        merged.totals.accumulate(stats.totals);
        for (provider, totals) in stats.providers {
            merged.providers.entry(provider).or_default().accumulate(totals);
        }
        for UsageModel { provider, model, totals } in stats.models {
            merged.models.entry((provider, model)).or_default().accumulate(totals);
        }
        for UsageBucket { start, totals } in stats.buckets {
            merged.buckets.entry(start).or_default().accumulate(totals);
        }
    }
    merged.finish()
}
