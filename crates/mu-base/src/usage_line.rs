//! The usage lines under replies (`[display.usage]`), derived from stored messages so that a live
//! turn and a reloaded one read the same.

use crate::events::AgentEvent;
use crate::message::{Message, StopReason, Usage, is_dismissal, is_prompt, is_reminder_message};
use crate::units::{format_number, format_span};
use std::time::Duration;

/// The names `[display.usage] items` takes, in the order a line shows them.
pub const ITEM_NAMES: [&str; 12] = [
    "turn.time",
    "turn.tokens",
    "turn.cost",
    "request.stamp",
    "request.delta",
    "request.duration",
    "request.input",
    "request.output",
    "request.cache",
    "request.ttft",
    "request.cost",
    "request.rate",
];

/// A set of `ITEM_NAMES`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsageItems(u16);

impl UsageItems {
    /// The turn's time, tokens and cost.
    pub const TURN: Self = Self(0b111);

    /// The named items; a name that is not one is left out.
    pub fn of<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Self(names.into_iter().filter_map(|n| ITEM_NAMES.iter().position(|i| *i == n)).fold(0, |s, i| s | 1 << i))
    }

    fn has(self, name: &str) -> bool {
        self.0 & Self::of([name]).0 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl<'de> serde::Deserialize<'de> for UsageItems {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Vec::<String>::deserialize(d).map(|names| Self::of(names.iter().map(String::as_str)))
    }
}

/// Sums a turn's requests. Feed it every message of a conversation in order.
#[derive(Clone, Copy, Debug, Default)]
pub struct UsageTally {
    /// When the message that opened the turn was sent.
    started: Option<i64>,
    input: u64,
    output: u64,
    cost: f64,
    /// The message before this one was mu's end-of-turn reminder.
    reminded: bool,
}

impl UsageTally {
    /// The lines that go under `m`: its request's, then the turn's when it ends one.
    pub fn observe(&mut self, m: &Message, items: UsageItems) -> Vec<String> {
        let reminded = std::mem::replace(&mut self.reminded, is_reminder_message(m));
        match m {
            Message::User { timestamp, .. } => {
                if is_prompt(m) {
                    *self = Self { started: Some(*timestamp), ..Self::default() };
                } else if self.input == 0 && self.output == 0 && self.cost == 0.0 {
                    self.started = Some(*timestamp);
                }
                Vec::new()
            }
            Message::Assistant { .. } if reminded && is_dismissal(m) => Vec::new(),
            Message::Assistant { usage, stop_reason, timestamp, .. } => {
                let elapsed = self.started.and_then(|s| u64::try_from(timestamp - s).ok()).filter(|ms| *ms > 0);
                self.input += usage.input + usage.cache_write;
                self.output += usage.output;
                self.cost += usage.cost.total;
                let mut lines: Vec<String> = request_line(usage, *timestamp, elapsed, items).into_iter().collect();
                if *stop_reason != StopReason::ToolUse {
                    lines.extend(self.turn_line(elapsed, items));
                    *self = Self::default();
                }
                lines
            }
            Message::ToolResult { .. } => Vec::new(),
        }
    }

    fn turn_line(&self, elapsed: Option<u64>, items: UsageItems) -> Option<String> {
        if self.input + self.output == 0 && self.cost == 0.0 {
            return None;
        }
        let mut parts = Vec::new();
        if items.has("turn.time") {
            parts.extend(elapsed.map(time));
        }
        if items.has("turn.tokens") {
            parts.push(format!("{} tok", format_number(self.input + self.output)));
        }
        if items.has("turn.cost") {
            parts.extend(cost(self.cost));
        }
        (!parts.is_empty()).then(|| format!("{} this turn", parts.join(" · ")))
    }
}

fn request_line(usage: &Usage, at: i64, elapsed: Option<u64>, items: UsageItems) -> Option<String> {
    let mut parts = Vec::new();
    if items.has("request.stamp") {
        parts.extend(
            jiff::Timestamp::from_millisecond(at)
                .ok()
                .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M").to_string()),
        );
    }
    if items.has("request.delta") {
        parts.extend(elapsed.map(|ms| format!("Δ {}", time(ms))));
    }
    let took = usage.duration_ms.filter(|ms| *ms > 0);
    if items.has("request.duration") {
        parts.extend(took.map(|ms| format!("took {}", time(ms))));
    }
    if items.has("request.input") {
        parts.push(format!("in {}", format_number(usage.input + usage.cache_write)));
    }
    if items.has("request.output") {
        parts.push(format!("out {}", format_number(usage.output)));
    }
    if items.has("request.cache") && usage.cache_read > 0 {
        parts.push(format!("cache {}", format_number(usage.cache_read)));
    }
    if items.has("request.ttft") {
        parts.extend(usage.ttft_ms.map(|ms| format!("ttft {}", time(ms))));
    }
    if items.has("request.cost") {
        parts.extend(cost(usage.cost.total));
    }
    if items.has("request.rate") && usage.output > 0 {
        parts.extend(took.map(|ms| format!("{:.1} tok/s", usage.output as f64 * 1000.0 / ms as f64)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn time(ms: u64) -> String {
    match ms {
        0..1_000 => format!("{ms}ms"),
        1_000..59_950 => format!("{:.1}s", ms as f64 / 1e3),
        _ => format_span(Duration::from_millis(ms.max(60_000))),
    }
}

fn cost(usd: f64) -> Option<String> {
    (usd > 0.0).then(|| if usd < 0.005 { "<$0.01".into() } else { format!("${usd:.2}") })
}

/// The lines of a stored conversation, placed as `message::events_of` takes its extra events.
pub fn history_extras(messages: &[Message], items: UsageItems) -> Vec<(usize, AgentEvent)> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut tally = UsageTally::default();
    let lines = messages.iter().enumerate().flat_map(|(i, m)| {
        tally.observe(m, items).into_iter().map(move |text| (i + 1, AgentEvent::UsageLine { text }))
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(at: i64, text: &str) -> Message {
        serde_json::from_value(json!({"role": "user", "content": text, "timestamp": at})).unwrap()
    }

    fn reply(at: i64, stop: &str, input: u64, output: u64, cost: f64) -> Message {
        serde_json::from_value(json!({"role": "assistant", "content": [{"type": "text", "text": "ok"}],
            "api": "a", "provider": "p", "model": "m", "stopReason": stop, "timestamp": at,
            "usage": {"input": input, "output": output, "cacheRead": 12_000, "cacheWrite": 100,
                "cost": {"total": cost}, "durationMs": 2000, "ttftMs": 900}}))
        .unwrap()
    }

    fn lines(messages: &[Message], items: UsageItems) -> Vec<String> {
        history_extras(messages, items)
            .into_iter()
            .map(|(_, e)| match e {
                AgentEvent::UsageLine { text } => text,
                _ => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn a_turn_sums_its_requests_under_the_answer_that_ends_it() {
        let turn = [user(1_000, "go"), reply(2_000, "toolUse", 1000, 200, 0.01), reply(5_000, "stop", 1500, 100, 0.01)];
        assert_eq!(lines(&turn, UsageItems::TURN), ["4.0s · 3K tok · $0.02 this turn"]);
        let mut two = turn.to_vec();
        two.extend([user(10_000, "again"), reply(75_000, "stop", 100, 50, 0.0)]);
        assert_eq!(lines(&two, UsageItems::TURN)[1], "1m 5s · 250 tok this turn");
    }

    #[test]
    fn an_unfinished_turn_is_not_counted_in_the_next() {
        let messages = [
            user(1_000, "go"),
            reply(2_000, "toolUse", 9000, 9000, 1.0),
            user(100_000, "never mind"),
            reply(101_000, "stop", 900, 0, 0.001),
        ];
        assert_eq!(lines(&messages, UsageItems::TURN), ["1.0s · 1K tok · <$0.01 this turn"]);
    }

    #[test]
    fn chosen_items_shape_the_lines() {
        let turn = [user(1_000, "go"), reply(5_000, "stop", 1000, 100, 0.02)];
        assert_eq!(lines(&turn, UsageItems::of(["turn.cost"])), ["$0.02 this turn"]);
        let requests = UsageItems::of([
            "request.delta",
            "request.duration",
            "request.input",
            "request.output",
            "request.cache",
            "request.ttft",
            "request.cost",
            "request.rate",
            "nonsense",
        ]);
        assert_eq!(
            lines(&turn, requests),
            ["Δ 4.0s · took 2.0s · in 1.1K · out 100 · cache 12K · ttft 900ms · $0.02 · 50.0 tok/s"]
        );
        assert!(lines(&turn, UsageItems::default()).is_empty());
    }
}
