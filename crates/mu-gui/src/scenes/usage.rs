use super::{Build, Scene};
use crate::theme::Theme;
use crate::views::usage::{self, Actions, Data, Tab};
use gpui::{AnyElement, App, Window};
use mu_front::host::usage::remote::{Issue, NEEDS_AGENT_OR_REMOTE};
use mu_front::host::usage::view::host_notes;
use mu_front::host::usage::{
    AccountId, AccountKey, AccountLimits, LimitsSnapshot, LimitsSource, MergedUsage, UsageBucket, UsageLimit,
    UsageModel, UsageRange, UsageStats, UsageTotals,
};
use std::rc::Rc;

pub fn scenes() -> Vec<Scene> {
    let scene = |name, height, build: Build| Scene { area: "usage", name, width: 820.0, height, light: true, build };
    vec![
        scene("Limits", 540.0, limits),
        scene("Cost with unpriced replies", 590.0, cost),
        scene("Tokens", 600.0, tokens),
        scene("Refreshing with cached limits and host notes", 650.0, refreshing),
        scene("No account limits after refresh", 310.0, empty),
    ]
}

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const NOW: i64 = 1_797_163_200_000;

fn limit(label: &str, hours: i64, percent: f64, remaining_minutes: i64) -> UsageLimit {
    UsageLimit {
        id: label.into(),
        label: label.into(),
        window_id: None,
        window_label: None,
        duration_ms: Some(hours * HOUR),
        resets_at: Some(NOW + remaining_minutes * 60_000),
        tier: None,
        model_id: None,
        shared: None,
        shared_group: None,
        used_fraction: Some(percent / 100.0),
        status: None,
    }
}

fn accounts() -> [AccountLimits; 3] {
    let account = |provider: &str, email: &str, plan: Option<&str>, source, limits| AccountLimits {
        identity: Some(AccountKey { provider: provider.into(), id: AccountId::Email(email.into()) }),
        source,
        fetched_at: NOW,
        provider: provider.into(),
        account_label: Some(email.into()),
        plan: plan.map(str::to_owned),
        limits,
    };
    let mut opus = limit("7d", 168, 45.0, 54 * 60);
    opus.tier = Some("Opus".into());
    let mut gemini = limit("Gemini Models", 168, 28.0, 102);
    gemini.id = "gemini-weekly".into();
    gemini.window_id = Some("weekly".into());
    gemini.tier = Some("gemini".into());
    let mut third_party = limit("Claude and GPT models", 5, 20.0, 160);
    third_party.id = "3p-5h".into();
    third_party.window_id = Some("5h".into());
    third_party.tier = Some("3p".into());
    [
        account(
            "Anthropic",
            "dev@example.com",
            Some("Max 20x"),
            LimitsSource::Gateway,
            vec![limit("5h", 5, 62.0, 73), limit("7d", 168, 31.0, 54 * 60), opus],
        ),
        account(
            "OpenAI",
            "work@example.com",
            Some("Codex Pro"),
            LimitsSource::Gateway,
            vec![limit("5h", 5, 12.0, 272), limit("7d", 168, 81.0, 37 * 60)],
        ),
        account("Antigravity", "dev@example.com", None, LimitsSource::Antigravity, vec![gemini, third_party]),
    ]
}

fn stats(range: UsageRange) -> UsageStats {
    let (span, step) = if range == UsageRange::Hours24 { (HOUR, 4) } else { (DAY, 1) };
    let mut stats = UsageStats::default();
    for (provider, model, input, output, cache_read, cache_write, replies, unpriced_replies, cost) in [
        ("Anthropic", "claude-opus-4-6", 12_400, 940, 136_000, 6_000, 6, 0, 0.52),
        ("OpenAI", "gpt-5.3-codex", 9_700, 1_180, 51_600, 0, 9, 1, 0.23),
        ("Antigravity", "gemini-3-pro", 4_300, 540, 16_600, 0, 3, 3, 0.0),
    ] {
        let totals = UsageTotals { input, output, cache_read, cache_write, replies, unpriced_replies, cost };
        let model_totals = scale(totals, 100);
        stats.providers.insert(provider.into(), model_totals);
        stats.models.push(UsageModel { provider: provider.into(), model: model.into(), totals: model_totals });
        stats.totals.input += input;
        stats.totals.output += output;
        stats.totals.cache_read += cache_read;
        stats.totals.cache_write += cache_write;
        stats.totals.replies += replies;
        stats.totals.unpriced_replies += unpriced_replies;
        stats.totals.cost += cost;
    }
    stats.buckets = [8, 17, 12, 24, 6, 21, 12]
        .into_iter()
        .enumerate()
        .map(|(i, weight)| UsageBucket {
            start: NOW.div_euclid(span) * span - (6 - i as i64) * step * span,
            totals: scale(stats.totals, weight),
        })
        .collect();
    stats.totals = scale(stats.totals, 100);
    stats
}

fn scale(t: UsageTotals, n: u64) -> UsageTotals {
    UsageTotals {
        replies: t.replies * n,
        unpriced_replies: t.unpriced_replies * n,
        input: t.input * n,
        output: t.output * n,
        cache_read: t.cache_read * n,
        cache_write: t.cache_write * n,
        cost: t.cost * n as f64,
    }
}

fn fixture(t: &Theme, tab: Tab, range: UsageRange, busy: bool, no_accounts: bool) -> AnyElement {
    let fetched_at = if busy { NOW - 2 * HOUR } else { NOW };
    let accounts = if no_accounts {
        Vec::new()
    } else {
        accounts().into_iter().map(|account| AccountLimits { fetched_at, ..account }).collect()
    };
    let merged = MergedUsage {
        limits: Some(LimitsSnapshot { fetched_at, accounts }),
        stats: if no_accounts { UsageStats::default() } else { stats(range) },
        limits_errors: if busy { vec![("devbox".into(), "Cached account limits may be stale".into())] } else { vec![] },
    };
    let mut issues = Vec::new();
    let unavailable = Issue::Unavailable(NEEDS_AGENT_OR_REMOTE);
    let failed = Issue::Failed("Connection timed out".into());
    if busy || no_accounts {
        issues.push(("sandbox", &unavailable));
    }
    if busy {
        issues.push(("devbox", &failed));
    }
    let notes = host_notes(issues, &merged.limits_errors);
    usage::render(
        t,
        &Data {
            tab,
            range,
            merged: &merged,
            busy,
            notes: &notes,
            now: NOW,
            scope: "Work profile · This Mac and devbox",
            hints: true,
        },
        Actions { tab: Rc::new(|_, _, _| {}), range: Rc::new(|_, _, _| {}), refresh: Rc::new(|_, _| {}) },
        &gpui::ScrollHandle::new(),
    )
}

fn limits(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    fixture(t, Tab::Limits, UsageRange::Days7, false, false)
}

fn cost(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    fixture(t, Tab::Cost, UsageRange::Days7, false, false)
}

fn tokens(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    fixture(t, Tab::Tokens, UsageRange::Hours24, false, false)
}

fn refreshing(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    fixture(t, Tab::Limits, UsageRange::Days7, true, false)
}

fn empty(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    fixture(t, Tab::Limits, UsageRange::Days7, false, true)
}
