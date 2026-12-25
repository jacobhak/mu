pub mod native;

use super::convert::{normalize_id, paired, tool_list, unavailable};
use super::usage;
use super::{SseFrames, WireFormat};
use crate::provider::refusal_dump::RefusalDump;
use crate::provider::retry;
use crate::provider::sse::SseDecoder;
use crate::provider::types::{Decoder, ProviderError, Request, StreamEvent};
use mu_base::message::{Block, Message, StopReason, Usage, now_ms};
use mu_base::models::{ModelSpec, Thinking, same_origin};
use mu_base::tool::ToolDef;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The gateway route sends `body`; a direct one the API-key body with its betas.
pub struct Anthropic {
    pub direct: bool,
}

impl WireFormat for Anthropic {
    fn url(&self, base: &str) -> String {
        format!("{base}/v1/messages")
    }

    fn headers(&self, req: &Request) -> Vec<(&'static str, String)> {
        let mut headers = vec![("anthropic-version", "2023-06-01".to_string())];
        if self.direct {
            let betas = native::betas(req);
            if !betas.is_empty() {
                headers.push(("anthropic-beta", betas.join(",")));
            }
        } else if matches!(req.model.provider.as_str(), "openai" | "openai-codex" | "openrouter")
            && let Some(id) = req.cache_session()
        {
            headers.push(("x-session-id", id.to_string()));
        }
        headers
    }

    fn body(&self, req: &Request) -> Value {
        if self.direct { native::body(req).0 } else { body(req) }
    }

    fn decoder(&self, req: &Request, dump: Option<RefusalDump>) -> Box<dyn Decoder> {
        Box::new(Assembler { dump, ..Assembler::new(req.model) })
    }
}

impl Decoder for Assembler {
    fn feed(&mut self, chunk: &[u8], ev: &mut dyn FnMut(StreamEvent)) -> Result<Option<Message>, ProviderError> {
        Assembler::feed(self, chunk, ev)
    }

    fn saw_data(&self) -> bool {
        self.sse.saw_data
    }

    fn usage(&self) -> Usage {
        self.usage.clone()
    }
}

/// The gateway surfaces thrown pre-flight errors (an unsupported effort, an unknown model, ...)
/// as in-stream `api_error` events. Those are permanent: retrying only burns the backoff budget.
fn permanent(kind: &str, msg: &str) -> bool {
    let m = msg.to_lowercase();
    kind == "api_error" && (m.contains("not supported") || m.contains("unsupported"))
}

/// Maps an in-stream error event to a retry class by its error type name.
pub fn stream_error(kind: &str, msg: &str) -> ProviderError {
    if kind == "rate_limit_error"
        || (matches!(kind, "api_error" | "upstream_error") && (msg.starts_with("429 ") || msg.starts_with("HTTP 429")))
    {
        return ProviderError::RateLimit { msg: msg.into(), retry_after: retry::hint(msg) };
    }
    let retryable = !permanent(kind, msg)
        && (matches!(kind, "overloaded_error" | "rate_limit_error" | "api_error" | "upstream_error")
            || retry::stream_drop(kind, msg));
    retry::classify(retry::name_drop(kind, msg), None, retryable, false)
}

/// The thinking budget must leave room for the answer: at most `max_tokens - 1024`, and
/// Anthropic needs at least 1024. Below that, thinking is turned off for the request.
pub fn clamp_budget(budget: Option<u32>, max_tokens: u32) -> Option<u32> {
    let b = budget?.min(max_tokens.saturating_sub(1024));
    (b >= 1024).then_some(b)
}

/// The output cap: the request's, else the model's maximum.
pub(super) fn output_cap(req: &Request) -> u32 {
    req.max_tokens.unwrap_or(req.model.max_output)
}

/// The fields both flavours send. A direct request names the model by its wire id.
pub(super) fn base_body(model: &str, max_tokens: u32, messages: Vec<Value>) -> Value {
    json!({"model": model, "max_tokens": max_tokens, "stream": true, "messages": messages})
}

/// The tools in Anthropic's shape.
pub(super) fn tools_json(tools: &[ToolDef]) -> Vec<Value> {
    tool_list(
        tools,
        |name, description, schema| json!({"name": name, "description": description, "input_schema": schema}),
    )
}

/// The gateway takes the full `provider/model` id and adds prompt caching itself.
pub fn body(req: &Request) -> Value {
    let max_tokens = output_cap(req);
    // The gateway's Anthropic route has no `persistent`.
    let level = req.thinking.get().effective(false);
    let budget = clamp_budget(level.budget(), max_tokens);
    let th = match budget {
        Some(b) => json!({"type":"enabled","budget_tokens":b}),
        None => json!({"type":"disabled"}),
    };
    let tools = tools_json(req.tools);
    let mut body = base_body(&req.model.id, max_tokens, to_wire(req.messages, req.model));
    body["system"] = json!([{"type":"text","text":req.system}]);
    body["thinking"] = th;
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    if level != Thinking::Off && budget.is_some() {
        body["output_config"] = json!({"effort": level.as_str()});
    }
    body
}

pub fn to_wire(messages: &[Message], model: &ModelSpec) -> Vec<Value> {
    let messages = paired(messages);
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    let mut push = |role: &str, blocks: Vec<Value>| match out.last_mut() {
        Some((r, c)) if r == role => c.extend(blocks),
        _ => out.push((role.to_string(), blocks)),
    };
    for m in messages.iter() {
        match m {
            Message::User { content, .. } => {
                let b: Vec<Value> = content
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } if !text.is_empty() => Some(json!({"type":"text","text":text})),
                        Block::Image(i) => Some(image_json(i)),
                        _ => None,
                    })
                    .collect();
                if !b.is_empty() {
                    push("user", b);
                }
            }
            Message::Assistant { content, api, provider, .. } => {
                let origin = same_origin(api, provider, model);
                let mut b = Vec::new();
                for blk in content {
                    match blk {
                        Block::Thinking { thinking, thinking_signature: Some(sig), .. } if origin => {
                            b.push(json!({"type":"thinking","thinking":thinking,"signature":sig}))
                        }
                        Block::RedactedThinking { data } if origin => {
                            b.push(json!({"type":"redacted_thinking","data":data}))
                        }
                        Block::Text { text } if !text.is_empty() => b.push(json!({"type":"text","text":text})),
                        Block::ToolCall { id, name, arguments } => {
                            b.push(json!({"type":"tool_use","id":normalize_id(id),"name":name,"input":arguments}))
                        }
                        _ => {}
                    }
                }
                if !b.is_empty() {
                    push("assistant", b);
                }
            }
            Message::ToolResult { tool_call_id, content, is_error, .. } => {
                let c: Vec<Value> = content
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } => Some(json!({"type":"text","text":text})),
                        Block::Image(i) => Some(image_json(i)),
                        _ => None,
                    })
                    .collect();
                push(
                    "user",
                    vec![
                        json!({"type":"tool_result","tool_use_id":normalize_id(tool_call_id),"content":c,"is_error":is_error}),
                    ],
                );
            }
        }
    }
    out.into_iter().map(|(role, content)| json!({"role":role,"content":content})).collect()
}

/// An image block, its bytes read back from the blob store; a text note if they are gone.
fn image_json(i: &mu_base::message::Image) -> Value {
    match mu_base::image::resolve(&i.data) {
        Some(data) => json!({"type":"image","source":{"type":"base64","media_type":i.mime_type,"data":data}}),
        None => json!({"type":"text","text":unavailable(i)}),
    }
}

enum Open {
    Text(String),
    Thinking(String, Option<String>),
    Redacted(String),
    Tool { id: String, name: String, json: String },
    Ignored,
}

pub struct Assembler {
    model: String,
    provider: String,
    api: &'static str,
    sse: SseDecoder,
    blocks: BTreeMap<u64, Open>,
    done: Vec<Block>,
    usage: Usage,
    stop: StopReason,
    response_id: Option<String>,
    refusal: Option<bool>,
    /// Tracks content even when the stream didn't close a block, or mu doesn't render its type.
    reasoning: bool,
    replay_safe: bool,
    dump: Option<RefusalDump>,
}

impl Assembler {
    pub fn new(model: &ModelSpec) -> Self {
        Self {
            model: model.id.clone(),
            provider: model.provider.clone(),
            api: model.api.as_str(),
            sse: SseDecoder::default(),
            blocks: BTreeMap::new(),
            done: Vec::new(),
            usage: Usage::default(),
            stop: StopReason::Stop,
            response_id: None,
            refusal: None,
            reasoning: false,
            replay_safe: true,
            dump: None,
        }
    }

    fn frame(&mut self, data: &str, ev: &mut dyn FnMut(StreamEvent)) -> Result<Option<Message>, ProviderError> {
        let v: Value = serde_json::from_str(data).map_err(|e| ProviderError::Fatal(format!("bad stream json: {e}")))?;
        if let Some(dump) = &mut self.dump {
            dump.event(&v);
        }
        let idx = v["index"].as_u64().unwrap_or(0);
        match v["type"].as_str().unwrap_or("") {
            "message_start" => {
                self.response_id = v["message"]["id"].as_str().map(String::from);
                usage::anthropic_usage(&mut self.usage, &v["message"]["usage"]);
            }
            "content_block_start" => {
                let cb = &v["content_block"];
                let open = match cb["type"].as_str() {
                    Some("text") => {
                        let text = cb["text"].as_str().unwrap_or_default();
                        self.replay_safe &= text.trim().is_empty();
                        Open::Text(text.into())
                    }
                    Some("thinking") => {
                        let thinking = cb["thinking"].as_str().unwrap_or_default();
                        self.reasoning |= !thinking.trim().is_empty();
                        Open::Thinking(thinking.into(), None)
                    }
                    Some("redacted_thinking") => {
                        self.reasoning = true;
                        Open::Redacted(cb["data"].as_str().unwrap_or_default().into())
                    }
                    Some("tool_use") => {
                        self.replay_safe = false;
                        let id: String = cb["id"].as_str().unwrap_or("").into();
                        let name: String = cb["name"].as_str().unwrap_or("").into();
                        ev(StreamEvent::ToolCallStart { id: &id, name: &name });
                        Open::Tool { id, name, json: String::new() }
                    }
                    _ => {
                        self.replay_safe = false;
                        Open::Ignored
                    }
                };
                self.blocks.insert(idx, open);
            }
            "content_block_delta" => {
                let d = &v["delta"];
                let s = |k: &str| d[k].as_str().unwrap_or("");
                match (self.blocks.get_mut(&idx), d["type"].as_str()) {
                    (Some(Open::Text(t)), Some("text_delta")) => {
                        self.replay_safe &= s("text").trim().is_empty();
                        t.push_str(s("text"));
                        ev(StreamEvent::Text(s("text")));
                    }
                    (Some(Open::Thinking(t, _)), Some("thinking_delta")) => {
                        self.reasoning |= !s("thinking").trim().is_empty();
                        t.push_str(s("thinking"));
                        ev(StreamEvent::Thinking(s("thinking")));
                    }
                    (Some(Open::Thinking(_, sig)), Some("signature_delta")) => *sig = Some(s("signature").into()),
                    (Some(Open::Tool { id, json, .. }), Some("input_json_delta")) => {
                        json.push_str(s("partial_json"));
                        ev(StreamEvent::ToolCallDelta { id, json: s("partial_json") });
                    }
                    _ => {}
                }
            }
            "content_block_stop" => match self.blocks.remove(&idx) {
                Some(Open::Text(text)) => self.done.push(Block::text(text)),
                Some(Open::Redacted(data)) => self.done.push(Block::RedactedThinking { data }),
                Some(Open::Thinking(thinking, sig)) => {
                    self.done.push(Block::Thinking { thinking, thinking_signature: sig, secs: None })
                }
                Some(Open::Tool { id, name, json }) => {
                    let arguments = if json.trim().is_empty() {
                        json!({})
                    } else {
                        serde_json::from_str(&json).unwrap_or_else(|_| json!({"__invalid_json": json}))
                    };
                    self.done.push(Block::ToolCall { id, name, arguments });
                }
                _ => {}
            },
            "message_delta" => {
                if let Some(r) = v["delta"]["stop_reason"].as_str() {
                    self.stop = usage::anthropic_stop(r);
                    self.refusal =
                        (r == "refusal").then(|| v["delta"]["stop_details"]["category"] == "reasoning_extraction");
                }
                usage::anthropic_usage(&mut self.usage, &v["usage"]);
            }
            "message_stop" => {
                let reply = Message::Assistant {
                    content: std::mem::take(&mut self.done),
                    api: self.api.into(),
                    provider: self.provider.clone(),
                    model: self.model.clone(),
                    usage: self.usage.clone(),
                    stop_reason: if self.refusal.is_some() { StopReason::Error } else { self.stop },
                    timestamp: now_ms(),
                    response_id: self.response_id.clone(),
                    error_message: self.refusal.map(|_| "stop reason: refusal".into()),
                };
                if let Some(reasoning_extraction) = self.refusal {
                    if let Some(dump) = self.dump.take() {
                        ev(StreamEvent::Notice(match dump.save(&reply) {
                            Ok(path) => format!("refused request saved to {}", path.display()),
                            Err(e) => format!("could not save the refused request: {e}"),
                        }));
                    }
                    return Err(if reasoning_extraction && self.reasoning && self.replay_safe {
                        ProviderError::ReasoningRefusal
                    } else {
                        ProviderError::Fatal("the model declined to continue (stop reason: refusal)".into())
                    });
                }
                return Ok(Some(reply));
            }
            "error" => {
                return Err(stream_error(
                    v["error"]["type"].as_str().unwrap_or(""),
                    v["error"]["message"].as_str().unwrap_or("unknown stream error"),
                ));
            }
            _ => {}
        }
        Ok(None)
    }
}

impl Assembler {
    pub fn feed(&mut self, chunk: &[u8], ev: &mut dyn FnMut(StreamEvent)) -> Result<Option<Message>, ProviderError> {
        super::feed(self, chunk, ev)
    }
}

impl SseFrames for Assembler {
    fn sse(&mut self) -> &mut SseDecoder {
        &mut self.sse
    }

    fn frame(&mut self, data: &str, ev: &mut dyn FnMut(StreamEvent)) -> Result<Option<Message>, ProviderError> {
        Assembler::frame(self, data, ev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(provider: &str) -> ModelSpec {
        ModelSpec::gateway(&format!("{provider}/m"), 1000, 100)
    }

    fn gw() -> ModelSpec {
        spec("anthropic")
    }

    fn sse() -> Vec<u8> {
        let ev = [
            json!({"type":"message_start","message":{"id":"m1"}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"héllo ✓"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"read","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"pa"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"th\":\"a\"}"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"input_tokens":5,"output_tokens":7}}),
            json!({"type":"message_stop"}),
        ];
        ev.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect::<String>().into_bytes()
    }

    fn run(chunks: &[&[u8]]) -> Message {
        let mut a = Assembler::new(&gw());
        let mut out = None;
        for c in chunks {
            if let Some(m) = a.feed(c, &mut |_| {}).unwrap() {
                out = Some(m);
            }
        }
        out.unwrap()
    }

    #[test]
    fn split_stream_equals_whole() {
        let all = sse();
        let whole = run(&[&all]);
        // split at every byte boundary, including mid-UTF-8 and mid-frame
        let singles: Vec<&[u8]> = all.chunks(1).collect();
        let split = run(&singles);
        let (
            Message::Assistant { content: a, stop_reason: sa, usage: ua, .. },
            Message::Assistant { content: b, stop_reason: sb, .. },
        ) = (&whole, &split)
        else {
            panic!()
        };
        assert_eq!(serde_json::to_string(a).unwrap(), serde_json::to_string(b).unwrap());
        assert_eq!(sa, sb);
        assert_eq!(*sa, StopReason::ToolUse);
        assert_eq!(ua.total_tokens, 12);
        let Block::ToolCall { arguments, .. } = &a[1] else { panic!() };
        assert_eq!(arguments, &json!({"path":"a"}));
        let Block::Text { text } = &a[0] else { panic!() };
        assert_eq!(text, "héllo ✓");
    }

    #[test]
    fn tool_call_events_stream_args() {
        let mut a = Assembler::new(&gw());
        let mut log: Vec<String> = vec![];
        for c in sse().chunks(1) {
            a.feed(c, &mut |e| match e {
                StreamEvent::ToolCallStart { id, name } => log.push(format!("start:{id}:{name}")),
                StreamEvent::ToolCallDelta { id, json } => log.push(format!("delta:{id}:{json}")),
                _ => {}
            })
            .unwrap();
        }
        assert_eq!(log.iter().filter(|l| l.starts_with("start:")).count(), 1);
        assert_eq!(log[0], "start:t1:read");
        let joined: String = log.iter().filter_map(|l| l.strip_prefix("delta:t1:")).collect();
        assert_eq!(joined, r#"{"path":"a"}"#);
    }

    #[test]
    fn gateway_stall_timeout_after_empty_deltas_is_retried() {
        // omp's gateway does not count empty content deltas as upstream progress, so a stall ends
        // as an in-stream api_error that must be retried, not a hang or a fatal turn error.
        let ev = [
            json!({"type":"message_start","message":{"id":"m1"}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":""}}),
            json!({"type":"ping"}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":""}}),
            json!({"type":"error","error":{"type":"api_error","message":"Anthropic stream stalled while waiting for the next event"}}),
        ];
        let mut a = Assembler::new(&gw());
        let mut text = String::new();
        let mut res = Ok(None);
        for e in ev {
            res = a.feed(format!("event: x\ndata: {e}\n\n").as_bytes(), &mut |e| {
                if let StreamEvent::Text(t) = e {
                    text.push_str(t);
                }
            });
            if res.is_err() {
                break;
            }
        }
        assert!(text.is_empty());
        assert!(matches!(res, Err(ProviderError::Retryable { .. })));
    }

    fn asst(blocks: Vec<Block>) -> Message {
        Message::Assistant {
            content: blocks,
            api: mu_base::models::Api::AnthropicMessages.as_str().into(),
            provider: "anthropic".into(),
            model: "m".into(),
            usage: Usage::default(),
            stop_reason: StopReason::ToolUse,
            timestamp: 0,
            response_id: None,
            error_message: None,
        }
    }

    #[test]
    fn wire_merges_results_and_drops_unsigned_thinking() {
        let tr = |id: &str| Message::ToolResult {
            tool_call_id: id.into(),
            tool_name: "read".into(),
            content: vec![Block::text("ok")],
            is_error: false,
            timestamp: 0,
            details: None,
        };
        let msgs = vec![
            asst(vec![
                Block::Thinking { thinking: "t".into(), thinking_signature: None, secs: None },
                Block::ToolCall { id: "a".into(), name: "read".into(), arguments: json!({}) },
                Block::ToolCall { id: "b".into(), name: "read".into(), arguments: json!({}) },
            ]),
            tr("a"),
            tr("b"),
            Message::user("next"),
        ];
        let w = to_wire(&msgs, &gw());
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["content"].as_array().unwrap().len(), 2);
        let u = w[1]["content"].as_array().unwrap();
        assert_eq!(u.len(), 3);
        assert_eq!(u[0]["type"], "tool_result");
        assert_eq!(u[2]["type"], "text");
    }

    #[test]
    fn user_image_follows_text_block() {
        use mu_base::message::UserInput;
        let input = UserInput {
            text: "look".into(),
            images: vec![mu_base::message::Image {
                data: "QUJD".into(),
                mime_type: "image/png".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let w = to_wire(&[Message::user_input(&input)], &gw());
        let c = w[0]["content"].as_array().unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0]["type"], "text");
        assert_eq!(c[1], json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}}));
    }

    #[test]
    fn tool_result_carries_its_images() {
        let img = mu_base::message::Image { data: "QUJD".into(), mime_type: "image/png".into(), ..Default::default() };
        let msgs = vec![
            asst(vec![Block::ToolCall { id: "a".into(), name: "read".into(), arguments: json!({}) }]),
            Message::ToolResult {
                tool_call_id: "a".into(),
                tool_name: "read".into(),
                content: vec![Block::text("Image: x.png"), Block::Image(img)],
                is_error: false,
                timestamp: 0,
                details: None,
            },
        ];
        let w = to_wire(&msgs, &gw());
        let c = w[1]["content"][0]["content"].as_array().unwrap();
        assert_eq!(c[0]["type"], "text");
        assert_eq!(c[1], json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}}));
    }

    #[test]
    fn message_start_usage_survives_a_sparse_message_delta() {
        let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":1200,\"cache_read_input_tokens\":800,\"output_tokens\":1}}}\n\n\
            event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
            event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
            event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":15}}\n\n\
            event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let m = run(&[sse.as_bytes()]);
        let Message::Assistant { usage, .. } = &m else { panic!() };
        assert_eq!((usage.input, usage.cache_read, usage.output), (1200, 800, 15));
    }

    #[test]
    fn a_refusal_without_reasoning_is_fatal() {
        let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\"}}\n\n\
            event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":2}}\n\n\
            event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let mut a = Assembler::new(&gw());
        let result = a.feed(sse.as_bytes(), &mut |_| {});
        assert!(matches!(result, Err(ProviderError::Fatal(e)) if e.contains("refusal")));
    }

    #[test]
    fn a_reasoning_extraction_refusal_with_only_thinking_is_recognised() {
        let reply = |extra: Option<Value>| {
            let mut ev = vec![
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}),
                json!({"type":"content_block_stop","index":0}),
            ];
            ev.extend(extra);
            ev.push(json!({"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"reasoning_extraction"}}}));
            ev.push(json!({"type":"message_stop"}));
            let sse: String = ev.iter().map(|e| format!("data: {e}\n\n")).collect();
            Assembler::new(&gw()).feed(sse.as_bytes(), &mut |_| {})
        };
        assert!(matches!(reply(None), Err(ProviderError::ReasoningRefusal)));
        for block in [
            json!({"type":"tool_use","id":"t","name":"read"}),
            json!({"type":"server_tool_use","id":"s","name":"web_search"}),
            json!({"type":"text","text":"partial reply"}),
        ] {
            let result = reply(Some(json!({"type":"content_block_start","index":1,"content_block":block})));
            assert!(matches!(result, Err(ProviderError::Fatal(_))), "{result:?}");
        }
    }

    #[test]
    fn gateway_wrapped_permanent_errors_fail_fast() {
        // omp's auth-gateway reports thrown validation errors (here: an unsupported effort) as
        // in-stream `api_error`; retrying those five times just delays the visible failure.
        let e = stream_error(
            "api_error",
            "Thinking effort medium is not supported by baseten/zai-org/GLM-5.3-Flash. Supported efforts: low, high, max",
        );
        assert!(matches!(e, ProviderError::Fatal(_)));
        assert!(matches!(stream_error("api_error", "upstream disconnected"), ProviderError::Retryable { .. }));
        assert!(matches!(stream_error("overloaded_error", "busy"), ProviderError::Retryable { .. }));
        assert!(matches!(stream_error("upstream_http2_stream_error", "cut"), ProviderError::Retryable { .. }));
        assert!(matches!(stream_error("", "Upstream HTTP/2 stream failed"), ProviderError::Retryable { .. }));
        assert!(matches!(stream_error("upstream_stream_truncated", "cut"), ProviderError::Retryable { .. }));
        assert!(matches!(stream_error("invalid_request_error", "not supported"), ProviderError::Fatal(_)));
    }
}

#[cfg(test)]
mod effort_tests {
    use super::*;
    use crate::provider::types::Request;
    use std::cell::Cell;
    use std::rc::Rc;

    fn wire(level: Thinking, max_tokens: u32) -> Value {
        let model = ModelSpec::gateway("anthropic/m", 1000, 100);
        let req = Request {
            model: &model,
            thinking: Rc::new(Cell::new(level)),
            system: "",
            tools: &[],
            messages: &[],
            max_tokens: Some(max_tokens),
            session_id: None,
        };
        body(&req)
    }

    #[test]
    fn new_levels_reach_the_wire_as_effort() {
        let x = wire(Thinking::XHigh, 100_000);
        assert_eq!(x["output_config"], json!({"effort": "xhigh"}));
        assert_eq!(x["thinking"], json!({"type":"enabled","budget_tokens":32768}));
        let m = wire(Thinking::Max, 100_000);
        assert_eq!(m["output_config"], json!({"effort": "max"}));
        assert_eq!(m["thinking"], json!({"type":"enabled","budget_tokens":64000}));
        assert_eq!(wire(Thinking::Persistent, 100_000), m, "the gateway route has no persistent");
        assert_eq!(wire(Thinking::Off, 100_000)["thinking"], json!({"type":"disabled"}));
        assert!(wire(Thinking::Off, 100_000).get("output_config").is_none());
    }

    #[test]
    fn max_budget_is_clamped_by_max_tokens() {
        let m = wire(Thinking::Max, 8000);
        assert_eq!(m["thinking"], json!({"type":"enabled","budget_tokens":6976}));
        assert_eq!(m["output_config"], json!({"effort": "max"}));
    }
}

#[cfg(test)]
mod redacted_tests {
    use super::*;

    #[test]
    fn redacted_thinking_round_trips_and_image_only_prompts_have_no_empty_text() {
        let model = ModelSpec::gateway("anthropic/m", 1, 1);
        let mut asm = Assembler::new(&model);
        let mut ev = |_: StreamEvent| {};
        let sse = "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"redacted_thinking\",\"data\":\"abc\"}}\n\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\ndata: {\"type\":\"message_stop\"}\n\n";
        let msg = asm.feed(sse.as_bytes(), &mut ev).unwrap().expect("message");
        let Message::Assistant { content, .. } = &msg else { panic!() };
        assert!(matches!(&content[0], Block::RedactedThinking { data } if data == "abc"));
        let w = to_wire(&[Message::user("hi"), msg], &model);
        assert_eq!(w[1]["content"][0], json!({"type":"redacted_thinking","data":"abc"}));
        let img = mu_base::message::UserInput {
            text: String::new(),
            images: vec![mu_base::message::Image {
                data: "x".into(),
                mime_type: "image/png".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let w = to_wire(&[Message::user_input(&img)], &model);
        assert_eq!(w[0]["content"].as_array().unwrap().len(), 1);
        assert_eq!(w[0]["content"][0]["type"], "image");
    }
}
