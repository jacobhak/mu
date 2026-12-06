//! Prompt-cache status formatting shared by the terminal and desktop front ends.

use crate::units::format_number;
use mu_base::events::{CACHE_TTL_MS, CacheBreak, CacheStatus};
use std::time::Duration;

/// Why the next message will miss the prompt cache, when it will.
pub fn cache_cold(c: &CacheStatus, now_ms: i64) -> Option<String> {
    let reason = match c.changed {
        Some(CacheBreak::Model) => "model changed",
        Some(CacheBreak::Thinking) => "thinking level changed",
        Some(CacheBreak::Tools) => "tool set changed",
        Some(CacheBreak::SystemPrompt) => "system prompt changed",
        Some(CacheBreak::Compacted) => "context was compacted",
        None => {
            let idle = now_ms - c.at_ms;
            return (idle > CACHE_TTL_MS).then(|| format!("expired after {} min idle", idle / 60_000));
        }
    };
    Some(reason.into())
}

/// How long until a warm cache expires, so the footer can redraw as it does; `None` when the next
/// request already misses (expired or something changed) or the cache is not in use.
pub fn cache_expires_in(c: &CacheStatus, now_ms: i64) -> Option<Duration> {
    if c.changed.is_some() {
        return None;
    }
    let left = c.at_ms + CACHE_TTL_MS - now_ms;
    // `cache_cold` flips once the idle time is *over* the TTL: land just past it.
    (left >= 0).then(|| Duration::from_millis(left as u64 + 50))
}

/// Share of the last reply's input the provider served from cache, rounded.
pub fn hit_percent(c: &CacheStatus) -> u64 {
    let total = c.cache_read + c.cache_write + c.input;
    (c.cache_read * 100 + total / 2).checked_div(total).unwrap_or(0)
}

/// `/session`'s two lines about the prompt cache: the last reply's hit, and the next request's fate.
pub fn cache_summary(c: &CacheStatus, now_ms: i64) -> String {
    let total = c.cache_read + c.cache_write + c.input;
    let first = format!(
        "Prompt cache: last reply read {}% from cache ({} of {} input tokens)",
        hit_percent(c),
        format_number(c.cache_read),
        format_number(total)
    );
    let next = match cache_cold(c, now_ms) {
        Some(reason) => format!("Next message: not cached — {reason}"),
        None => "Next message: likely cached".to_string(),
    };
    format!("{first}\n{next}")
}
