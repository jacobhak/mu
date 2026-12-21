//! Presentation data shared by the usage panels.

use super::{LimitsSource, UsageLimit, UsageRange, UsageStats, UsageTotals, remote::Issue};
use std::collections::{BTreeMap, BTreeSet};

pub const NO_ACCOUNT_LIMITS: &str = "No account limits available.";

pub struct HostNote {
    pub text: String,
}

/// One note per host; keep distinct reasons, but show repeated failures only once.
pub fn host_notes<'a>(
    issues: impl IntoIterator<Item = (&'a str, &'a Issue)>,
    limits_errors: &'a [(String, String)],
) -> Vec<HostNote> {
    let mut hosts = BTreeMap::<&str, (bool, BTreeSet<&str>)>::new();
    let mut add = |host: &'a str, failed, reason: &'a str| {
        let reason = reason.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("Unknown error.");
        let (has_failure, reasons) = hosts.entry(host).or_default();
        *has_failure |= failed;
        reasons.insert(reason);
    };
    for (host, issue) in issues {
        match issue {
            Issue::Unavailable(reason) => add(host, false, reason),
            Issue::Failed(reason) => add(host, true, reason),
        }
    }
    for (host, reason) in limits_errors {
        add(host, true, reason);
    }
    hosts
        .into_iter()
        .map(|(host, (failed, reasons))| HostNote {
            text: format!(
                "{host}: {}{}",
                if failed { "Could not refresh · " } else { "" },
                reasons.into_iter().collect::<Vec<_>>().join(" · "),
            ),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct CostRow {
    pub label: String,
    pub totals: UsageTotals,
}

/// Provider rows followed by model rows, each ordered by descending cost then label.
pub fn cost_rows(stats: &UsageStats) -> (Vec<CostRow>, Vec<CostRow>) {
    let mut providers: Vec<_> =
        stats.providers.iter().map(|(label, &totals)| CostRow { label: label.clone(), totals }).collect();
    let mut models = model_rows(stats);
    for rows in [&mut providers, &mut models] {
        rows.sort_by(|a, b| b.totals.cost.total_cmp(&a.totals.cost).then_with(|| a.label.cmp(&b.label)));
    }
    (providers, models)
}

/// Model rows ordered by descending total tokens (including cache reads and writes), then label.
pub fn token_rows(stats: &UsageStats) -> Vec<CostRow> {
    let mut rows = model_rows(stats);
    rows.sort_by(|a, b| b.totals.total_tokens().cmp(&a.totals.total_tokens()).then_with(|| a.label.cmp(&b.label)));
    rows
}

fn model_rows(stats: &UsageStats) -> Vec<CostRow> {
    stats
        .models
        .iter()
        .map(|model| {
            let label = match model.model.split_once('/') {
                Some((namespace, _)) if namespace == model.provider => model.model.clone(),
                Some(_) => format!("{} ({})", model.model, model.provider),
                None => format!("{}/{}", model.provider, model.model),
            };
            CostRow { label, totals: model.totals }
        })
        .collect()
}

pub fn cost(usd: f64) -> String {
    format!("${usd:.2}")
}

pub fn model_cost(totals: UsageTotals) -> String {
    if totals.unpriced_replies > 0 && totals.unpriced_replies == totals.replies {
        "—".into()
    } else {
        cost(totals.cost)
    }
}

pub fn unpriced_note(count: u64) -> Option<String> {
    let reply = if count == 1 { "reply" } else { "replies" };
    (count > 0).then(|| format!("Total excludes {count} unpriced {reply}."))
}

pub fn tokens(count: u128) -> String {
    crate::units::format_number(count.min(u128::from(u64::MAX)) as u64)
}

/// Formatted total input, output, cache read and cache write, in display order.
pub fn token_columns(totals: UsageTotals) -> [String; 4] {
    [totals.total_input_tokens(), totals.output.into(), totals.cache_read.into(), totals.cache_write.into()].map(tokens)
}

pub fn percent(fraction: Option<f64>) -> String {
    fraction.map(|f| f * 100.0).filter(|p| p.is_finite()).map_or_else(|| "—".into(), |p| format!("{p:.0}%"))
}

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

pub fn age(fetched_at: i64, now: i64) -> String {
    let elapsed = now.saturating_sub(fetched_at);
    if elapsed < SECOND { "updated just now".into() } else { format!("updated {} ago", duration(elapsed)) }
}

pub fn reset(resets_at: Option<i64>, now: i64) -> Option<String> {
    let remaining = resets_at?.saturating_sub(now);
    if remaining <= 0 {
        return Some("reset due".into());
    }
    let rest = match remaining {
        DAY.. => remaining % DAY / HOUR * HOUR,
        HOUR.. => remaining % HOUR / MINUTE * MINUTE,
        _ => 0,
    };
    let rest = if rest > 0 { format!(" {}", duration(rest)) } else { String::new() };
    Some(format!("resets in {}{rest}", duration(remaining.max(SECOND))))
}

fn duration(ms: i64) -> String {
    if ms >= DAY {
        format!("{}d", ms / DAY)
    } else if ms >= HOUR {
        format!("{}h", ms / HOUR)
    } else if ms >= MINUTE {
        format!("{}m", ms / MINUTE)
    } else {
        format!("{}s", ms / SECOND)
    }
}

pub fn limit_label(limit: &UsageLimit, source: LimitsSource) -> String {
    let mut label = limit.label.trim().to_owned();
    let window_id = limit.window_id.as_deref().map(str::trim);
    let window = limit.window_label.as_deref().filter(|s| !s.trim().is_empty()).or(window_id);
    let window = window.filter(|_| !window_id.is_some_and(|id| label_contains(&label, id)));
    let tier = limit.tier.as_deref().map(str::trim).filter(|tier| {
        // These Antigravity tier IDs identify quota groups already named in the label.
        source != LimitsSource::Antigravity || !matches!(*tier, "3p" | "gemini")
    });
    for detail in [window, tier].into_iter().flatten().map(str::trim).filter(|s| !s.is_empty()) {
        if !label_contains(&label, detail) {
            if !label.is_empty() {
                label.push_str(" · ");
            }
            label.push_str(detail);
        }
    }
    label
}

fn label_contains(label: &str, detail: &str) -> bool {
    fn words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty())
    }
    let label: Vec<_> = words(label).collect();
    let detail = detail.to_ascii_lowercase();
    let parts: Vec<_> = words(&detail).collect();
    if parts.is_empty() {
        return false;
    }
    if label.windows(parts.len()).any(|window| window.iter().zip(&parts).all(|(a, b)| a.eq_ignore_ascii_case(b))) {
        return true;
    }
    // Gateway labels may spell out a compact window ID: `7d` is already in `Claude 7 Day`.
    let (number, unit) = detail.split_at(detail.find(|c: char| !c.is_ascii_digit()).unwrap_or(detail.len()));
    let (singular, plural) = match unit {
        "h" => ("hour", "hours"),
        "d" => ("day", "days"),
        _ => return false,
    };
    label
        .windows(2)
        .any(|w| w[0] == number && (w[1].eq_ignore_ascii_case(singular) || w[1].eq_ignore_ascii_case(plural)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Normal,
    Warn,
    Error,
}

pub fn severity(fraction: Option<f64>) -> Severity {
    match fraction {
        Some(f) if f >= 0.8 => Severity::Error,
        Some(f) if f >= 0.5 => Severity::Warn,
        _ => Severity::Normal,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Cost,
    Tokens,
}

/// One value per UTC bucket intersecting the inclusive rolling range, including both partial edges.
/// Use the same `now` and `range` as for the stats query.
pub fn series(stats: &UsageStats, range: UsageRange, now: i64, metric: Metric) -> Vec<f64> {
    let (_, duration, span) = range_details(range);
    let first = now.saturating_sub(duration).div_euclid(span);
    let last = now.div_euclid(span);
    let mut values = vec![0.0; (last - first + 1) as usize];
    for bucket in &stats.buckets {
        let index = bucket.start.div_euclid(span);
        if (first..=last).contains(&index) {
            values[(index - first) as usize] = match metric {
                Metric::Cost => bucket.totals.cost,
                Metric::Tokens => bucket.totals.total_tokens() as f64,
            };
        }
    }
    values
}

pub fn range_label(range: UsageRange) -> &'static str {
    range_details(range).0
}

// Match the rolling durations and UTC bucket spans in stats::Index::stats.
fn range_details(range: UsageRange) -> (&'static str, i64, i64) {
    match range {
        UsageRange::Hours24 => ("24h", DAY, HOUR),
        UsageRange::Days7 => ("7d", 7 * DAY, DAY),
        UsageRange::Days30 => ("30d", 30 * DAY, DAY),
        UsageRange::Days90 => ("90d", 90 * DAY, DAY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::usage::{UsageBucket, UsageModel};

    #[test]
    fn notes_group_by_host_deduplicate_reasons_and_label_failures() {
        let unavailable = Issue::Unavailable(super::super::remote::NEEDS_AGENT_OR_REMOTE);
        let failure = Issue::Failed("Permission denied\nextra detail".into());
        let limits = [("devbox".into(), "Permission denied".into()), ("devbox".into(), "Stale limits".into())];
        let notes = host_notes([("idle", &unavailable), ("devbox", &failure)], &limits);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].text, "devbox: Could not refresh · Permission denied · Stale limits");
        assert_eq!(notes[1].text, "idle: Usage needs a running agent or a newer mu on the remote.");
    }

    #[test]
    fn rows_sort_by_raw_cost_or_tokens_and_break_ties_by_label() {
        let cheaper = UsageTotals { cost: 0.248, cache_read: 60, cache_write: 40, ..Default::default() };
        let dearer = UsageTotals { cost: 0.251, input: 20, output: 30, ..Default::default() };
        let stats = UsageStats {
            providers: [("b".into(), dearer), ("a".into(), dearer), ("c".into(), cheaper)].into(),
            models: vec![
                UsageModel { provider: "b".into(), model: "b/model".into(), totals: dearer },
                UsageModel { provider: "a".into(), model: "model".into(), totals: dearer },
                UsageModel { provider: "c".into(), model: "a/model".into(), totals: cheaper },
            ],
            ..Default::default()
        };
        let (providers, models) = cost_rows(&stats);
        assert_eq!(providers.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(models.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["a/model", "b/model", "a/model (c)"]);
        let rows = token_rows(&stats);
        assert_eq!(rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["a/model (c)", "a/model", "b/model"]);
        assert_eq!(rows[0].totals, cheaper);
    }

    #[test]
    fn cost_distinguishes_unpriced_models_from_small_or_zero_totals() {
        let mut totals = UsageTotals { replies: 2, unpriced_replies: 2, ..Default::default() };
        assert_eq!(model_cost(totals), "—");
        totals.unpriced_replies = 1;
        totals.cost = 0.001;
        assert_eq!(model_cost(totals), "$0.00");
        assert_eq!(model_cost(UsageTotals::default()), "$0.00");
        assert_eq!(unpriced_note(0), None);
        assert_eq!(unpriced_note(1).as_deref(), Some("Total excludes 1 unpriced reply."));
        assert_eq!(unpriced_note(2).as_deref(), Some("Total excludes 2 unpriced replies."));
    }

    #[test]
    fn percentage_display_does_not_drive_severity() {
        assert_eq!(cost(12.345), "$12.35");
        assert_eq!(tokens(1_500), "1.5K");
        assert_eq!(percent(None), "—");
        assert_eq!(percent(Some(1.25)), "125%");
        assert_eq!(percent(Some(0.499)), "50%");
        assert_eq!(percent(Some(0.799)), "80%");
        assert_eq!(severity(None), Severity::Normal);
        assert_eq!(severity(Some(0.499)), Severity::Normal);
        assert_eq!(severity(Some(0.5)), Severity::Warn);
        assert_eq!(severity(Some(0.799)), Severity::Warn);
        assert_eq!(severity(Some(0.8)), Severity::Error);
    }

    #[test]
    fn relative_times_use_milliseconds_and_handle_due_resets() {
        assert_eq!(age(0, 3 * MINUTE), "updated 3m ago");
        assert_eq!(age(1, 0), "updated just now");
        assert_eq!(reset(None, 0), None);
        assert_eq!(reset(Some(3 * HOUR), 0).as_deref(), Some("resets in 3h"));
        assert_eq!(reset(Some(1), 0).as_deref(), Some("resets in 1s"));
        assert_eq!(reset(Some(4 * HOUR + 34 * MINUTE), 0).as_deref(), Some("resets in 4h 34m"));
        assert_eq!(reset(Some(7 * DAY - 26 * MINUTE), 0).as_deref(), Some("resets in 6d 23h"));
        assert_eq!(reset(Some(2 * DAY + 59 * MINUTE), 0).as_deref(), Some("resets in 2d"));
        assert_eq!(reset(Some(0), 0).as_deref(), Some("reset due"));
        assert_eq!(reset(Some(0), 1).as_deref(), Some("reset due"));
    }

    #[test]
    fn limit_label_includes_only_missing_details() {
        let mut limit = UsageLimit {
            id: "anthropic:7d:sonnet".into(),
            label: "Claude 7 Day (Sonnet)".into(),
            window_id: Some("7d".into()),
            window_label: None,
            duration_ms: None,
            resets_at: None,
            tier: Some("sonnet".into()),
            model_id: None,
            shared: None,
            shared_group: None,
            used_fraction: None,
            status: None,
        };
        assert_eq!(limit_label(&limit, LimitsSource::Gateway), "Claude 7 Day (Sonnet)");
        limit.window_label = Some("7 Day".into());
        limit.label = "Claude 7d".into();
        assert_eq!(limit_label(&limit, LimitsSource::Gateway), "Claude 7d · sonnet");
        limit.label = "Claude".into();
        assert_eq!(limit_label(&limit, LimitsSource::Gateway), "Claude · 7 Day · sonnet");
        assert_eq!(limit_label(&limit, LimitsSource::Antigravity), "Claude · 7 Day · sonnet");
        for (tier, label) in [("3p", "Claude and GPT models"), ("gemini", "Gemini Models")] {
            limit.tier = Some(tier.into());
            limit.label = label.into();
            let cached: UsageLimit = serde_json::from_value(serde_json::to_value(&limit).unwrap()).unwrap();
            assert_eq!(limit_label(&cached, LimitsSource::Antigravity), format!("{label} · 7 Day"));
        }
    }

    #[test]
    fn series_keeps_partial_edges_and_zero_fills_in_chronological_order() {
        let totals =
            UsageTotals { input: 3, output: 2, cache_read: 5, cache_write: 7, cost: 2.5, ..Default::default() };
        let bucket = |start, totals| UsageBucket { start, totals };
        let stats = UsageStats {
            buckets: vec![
                bucket(-25 * HOUR, totals),
                bucket(-24 * HOUR, totals),
                bucket(-HOUR, UsageTotals { cost: 1.0, output: 4, ..Default::default() }),
                bucket(0, totals),
                bucket(HOUR, totals),
            ],
            ..Default::default()
        };
        let mut costs = vec![0.0; 25];
        costs[0] = 2.5;
        costs[23] = 1.0;
        costs[24] = 2.5;
        let mut tokens = vec![0.0; 25];
        tokens[0] = 17.0;
        tokens[23] = 4.0;
        tokens[24] = 17.0;
        assert_eq!(series(&stats, UsageRange::Hours24, MINUTE, Metric::Cost), costs);
        assert_eq!(series(&stats, UsageRange::Hours24, MINUTE, Metric::Tokens), tokens);
    }

    #[test]
    fn empty_series_spans_each_range_with_utc_buckets() {
        for (range, label, len) in [
            (UsageRange::Hours24, "24h", 25),
            (UsageRange::Days7, "7d", 8),
            (UsageRange::Days30, "30d", 31),
            (UsageRange::Days90, "90d", 91),
        ] {
            assert_eq!(range_label(range), label);
            assert_eq!(series(&UsageStats::default(), range, -1, Metric::Cost), vec![0.0; len]);
        }
    }
}
