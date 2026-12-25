use mu_base::message::Usage;
use mu_claude::StreamFrame;
use mu_provider::model::{cost::priced_id, pricing};
use mu_session::session::{file::SessionFile, tail::LIVE_COST_ENTRY};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct LiveCost {
    messages: HashMap<String, MessageCost>,
    streaming_id: Option<String>,
    total: f64,
}

impl LiveCost {
    pub(super) fn observe(&mut self, frame: &StreamFrame, session: &mut SessionFile) {
        let previous = self.total;
        match frame {
            StreamFrame::StreamEvent { event, parent_tool_use_id: None } => self.stream(event),
            StreamFrame::Assistant { message, parent_tool_use_id: None, .. } => self.assistant(message),
            _ => return,
        }
        if self.total != previous {
            session.custom(LIVE_COST_ENTRY, json!(self.total));
        }
    }

    pub(super) fn clear(&mut self, session: Option<&mut SessionFile>) {
        if self.total > 0.0
            && let Some(session) = session
        {
            session.custom(LIVE_COST_ENTRY, json!(0.0));
        }
        *self = Self::default();
    }

    fn stream(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("message_start") => {
                let message = &event["message"];
                self.streaming_id = message_id(message).map(String::from);
                self.assistant(message);
            }
            Some("message_delta") => {
                if let Some(message) = self.streaming_id.as_ref().and_then(|id| self.messages.get_mut(id)) {
                    self.total += message.update(None, &event["usage"]);
                }
            }
            Some("message_stop") => self.streaming_id = None,
            _ => {}
        }
    }

    fn assistant(&mut self, message: &Value) {
        let Some(id) = message_id(message) else { return };
        let entry = self.messages.entry(id.into()).or_default();
        self.total += entry.update(message["model"].as_str(), &message["usage"]);
    }
}

fn message_id(message: &Value) -> Option<&str> {
    message["id"].as_str().filter(|id| !id.is_empty())
}

#[derive(Default)]
struct MessageCost {
    model: Option<String>,
    usage: Usage,
    cache_write_1h: u64,
    cost: f64,
}

impl MessageCost {
    fn update(&mut self, model: Option<&str>, usage: &Value) -> f64 {
        if let Some(model) = model.filter(|model| !model.is_empty()) {
            self.model = Some(priced_id("anthropic", model));
        }
        // Deltas are cumulative but sparse, and per-block assistant frames can repeat older snapshots.
        for (total, value) in [
            (&mut self.usage.input, &usage["input_tokens"]),
            (&mut self.usage.output, &usage["output_tokens"]),
            (&mut self.usage.cache_read, &usage["cache_read_input_tokens"]),
            (&mut self.usage.cache_write, &usage["cache_creation_input_tokens"]),
            (&mut self.cache_write_1h, &usage["cache_creation"]["ephemeral_1h_input_tokens"]),
        ] {
            if let Some(value) = value.as_u64() {
                *total = (*total).max(value);
            }
        }
        let cost = self.model.as_deref().map_or(0.0, |model| price(model, &self.usage, self.cache_write_1h));
        cost - std::mem::replace(&mut self.cost, cost)
    }
}

fn price(model: &str, usage: &Usage, cache_write_1h: u64) -> f64 {
    let Some(cost) = pricing::cost(model, usage).or_else(|| {
        // Sonnet and Opus 5.6 have the same token rates as their respective 5.5 models.
        let equivalent = match model {
            "anthropic/claude-sonnet-5-6" => "anthropic/claude-sonnet-5-5",
            "anthropic/claude-opus-5-6" => "anthropic/claude-opus-5-5",
            _ => return None,
        };
        pricing::cost(equivalent, usage)
    }) else {
        return 0.0;
    };
    // Anthropic charges 2x input for 1h writes instead of the catalogue's 1.25x for 5m writes.
    let share_1h = cache_write_1h.min(usage.cache_write) as f64 / usage.cache_write.max(1) as f64;
    cost.total + cost.cache_write * share_1h * (2.0 / 1.25 - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn assert_total(cost: &LiveCost, expected: f64) {
        let actual = cost.total;
        assert!((actual - expected).abs() < 1e-12, "expected {expected}, got {actual}");
    }

    #[test]
    fn sparse_deltas_price_prompt_and_cumulative_output_before_message_stop() {
        mu_testutil::home();
        let mut cost = LiveCost::default();
        let message = json!({
            "id": "msg_1", "model": "claude-sonnet-5-6", "usage": {
                "input_tokens": 1000, "output_tokens": 1,
                "cache_read_input_tokens": 5000, "cache_creation_input_tokens": 2000,
                "cache_creation": {"ephemeral_5m_input_tokens": 1500, "ephemeral_1h_input_tokens": 500},
            },
        });
        cost.stream(&json!({"type": "message_start", "message": message}));
        assert_total(&cost, 0.00826);
        let delta = json!({"type": "message_delta", "usage": {"output_tokens": 100}});
        cost.stream(&delta);
        cost.stream(&delta);
        assert_total(&cost, 0.00925);
        cost.stream(&json!({"type": "message_delta", "usage": {"input_tokens": 1500}}));
        assert_total(&cost, 0.01025);
        cost.stream(&json!({"type": "message_stop"}));
        cost.assistant(&message);
        assert_total(&cost, 0.01025);
    }

    #[test]
    fn assistant_snapshots_are_counted_once_per_message_id() {
        mu_testutil::home();
        let mut cost = LiveCost::default();
        let message = |id, output| {
            json!({
                "id": id, "model": "claude-haiku-4-5",
                "usage": {"input_tokens": 1000, "output_tokens": output},
            })
        };
        cost.assistant(&message("msg_1", 100));
        cost.assistant(&message("msg_1", 100));
        assert_total(&cost, 0.0015);
        cost.assistant(&message("msg_2", 200));
        cost.assistant(&message("msg_1", 300));
        cost.assistant(&message("msg_1", 100));
        assert_total(&cost, 0.0045);
        cost.assistant(&json!({"id":"msg_3", "model":"claude-opus-5-6", "usage":{"input_tokens":1000}}));
        assert_total(&cost, 0.0085);
    }

    #[test]
    fn unidentifiable_or_unpriced_usage_does_not_change_the_estimate() {
        mu_testutil::home();
        let mut cost = LiveCost::default();
        cost.stream(&json!({"type": "message_delta", "usage": {"output_tokens": 100}}));
        cost.assistant(&json!({"model": "claude-haiku-4-5", "usage": {"input_tokens": 1000}}));
        cost.assistant(&json!({"id": "msg_1", "model": "unknown-model", "usage": {"input_tokens": 1000}}));
        assert_total(&cost, 0.0);
    }
}
