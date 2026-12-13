//! Wire stop reasons and usage. Input, cache reads and cache writes are disjoint in `Usage`.

use mu_base::message::{StopReason, Usage};
use serde_json::Value;

/// Anthropic's `message_delta.stop_reason`.
pub fn anthropic_stop(reason: &str) -> StopReason {
    match reason {
        "tool_use" => StopReason::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => StopReason::Length,
        _ => StopReason::Stop,
    }
}

/// Anthropic's `message_delta.usage`. A `message_delta` may carry only some fields: those present
/// replace the running values.
pub fn anthropic_usage(usage: &mut Usage, u: &Value) {
    let g = |k: &str| u[k].as_u64();
    if let Some(x) = g("input_tokens") {
        usage.input = x;
    }
    if let Some(x) = g("output_tokens") {
        usage.output = x;
    }
    if let Some(x) = g("cache_read_input_tokens") {
        usage.cache_read = x;
    }
    if let Some(x) = g("cache_creation_input_tokens") {
        usage.cache_write = x;
    }
    usage.total_tokens = usage.input + usage.output + usage.cache_read + usage.cache_write;
}

/// `input_tokens` includes the cached part, which is reported apart as `cache_read`. Reasoning
/// tokens are already inside `output_tokens`.
pub fn responses_usage(u: &Value) -> Usage {
    let input = u["input_tokens"].as_u64().unwrap_or(0);
    let output = u["output_tokens"].as_u64().unwrap_or(0);
    let details = &u["input_tokens_details"];
    openai_usage(input, output, details["cached_tokens"].as_u64(), details)
}

/// `prompt_tokens` includes the cached ones, which are reported apart as `cache_read`.
pub fn completions_usage(u: &Value) -> Usage {
    let prompt = u["prompt_tokens"].as_u64().unwrap_or(0);
    let output = u["completion_tokens"].as_u64().unwrap_or(0);
    let details = &u["prompt_tokens_details"];
    // DeepSeek and Moonshot can report hits only at the top level.
    let cached = details["cached_tokens"]
        .as_u64()
        .or_else(|| u["prompt_cache_hit_tokens"].as_u64())
        .or_else(|| u["cached_tokens"].as_u64());
    openai_usage(prompt, output, cached, details)
}

fn openai_usage(prompt: u64, output: u64, cached: Option<u64>, details: &Value) -> Usage {
    let cache_read = cached.unwrap_or(0).min(prompt);
    // OpenRouter and Moonshot count writes within prompt tokens, separately from reads.
    let cache_write = details["cache_write_tokens"].as_u64().unwrap_or(0).min(prompt - cache_read);
    Usage {
        input: prompt - cache_read - cache_write,
        output,
        cache_read,
        cache_write,
        total_tokens: prompt.saturating_add(output),
        ..Usage::default()
    }
}

/// A `finish_reason` as mu's stop reason. A stop that carries tool calls is a tool turn.
pub fn chat_stop(reason: Option<&str>, has_calls: bool) -> (StopReason, Option<String>) {
    match reason {
        None | Some("stop" | "end") => (if has_calls { StopReason::ToolUse } else { StopReason::Stop }, None),
        Some("length" | "max_tokens") => (StopReason::Length, None),
        Some("tool_calls" | "function_call") => (if has_calls { StopReason::ToolUse } else { StopReason::Stop }, None),
        Some(other) => (StopReason::Error, Some(format!("Provider finish_reason: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatible_openai_wires_split_cache_writes_out_of_prompt_tokens() {
        let responses = responses_usage(&serde_json::json!({
            "input_tokens": 30, "output_tokens": 15,
            "input_tokens_details": {"cached_tokens": 10, "cache_write_tokens": 3}
        }));
        let chat = completions_usage(&serde_json::json!({
            "prompt_tokens": 30, "completion_tokens": 15,
            "prompt_tokens_details": {"cached_tokens": 10, "cache_write_tokens": 3}
        }));
        for u in [responses, chat] {
            assert_eq!((u.input, u.output, u.cache_read, u.cache_write, u.total_tokens), (17, 15, 10, 3, 45));
        }
    }

    #[test]
    fn chat_cache_hit_aliases_do_not_add_to_prompt_tokens() {
        for field in ["prompt_cache_hit_tokens", "cached_tokens"] {
            let mut payload = serde_json::json!({"prompt_tokens": 30, "completion_tokens": 15});
            payload[field] = 10.into();
            let u = completions_usage(&payload);
            assert_eq!((u.input, u.cache_read, u.total_tokens), (20, 10, 45));
        }
    }

    #[test]
    fn anthropic_stop_reasons() {
        assert_eq!(anthropic_stop("model_context_window_exceeded"), StopReason::Length);
        assert_eq!(anthropic_stop("max_tokens"), StopReason::Length);
        assert_eq!(anthropic_stop("tool_use"), StopReason::ToolUse);
        assert_eq!(anthropic_stop("end_turn"), StopReason::Stop);
    }
}
