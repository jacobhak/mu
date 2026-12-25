//! Structural wire framing for `deflate-v1`: turns JSON wire lines into compact binary frames
//! with raw UTF-8 strings, interned tool call ids, delta-encoded `Status`/`Jobs`/`JobOutput`,
//! deduplicated streamed tool args/output, and raw binary blobs for base64 image/file fields.
//!
//! Every frame decodes back to an equivalent `serde_json::Value`, preserving unknown variants
//! and any future fields added by newer peers.

use base64::Engine as _;
use serde_json::{Map, Value};
use std::collections::{HashMap, VecDeque};

pub(crate) const TAG_JSON: u8 = 0x00;
const TAG_TEXT: u8 = 0x01;
const TAG_THINKING: u8 = 0x02;
const TAG_BLOCK_END: u8 = 0x03;
const TAG_TOOL_CALL_DELTA_NEW: u8 = 0x04;
const TAG_TOOL_CALL_DELTA: u8 = 0x05;
const TAG_TOOL_OUTPUT_NEW: u8 = 0x06;
const TAG_TOOL_OUTPUT: u8 = 0x07;
const TAG_TOOL_START: u8 = 0x08;
const TAG_TOOL_END: u8 = 0x09;
const TAG_STATUS_DELTA: u8 = 0x0A;
const TAG_JOBS_DELTA: u8 = 0x0B;
const TAG_JOB_OUTPUT_DELTA: u8 = 0x0C;
const TAG_JOB_OUTPUT_FULL: u8 = 0x0D;
const TAG_HOST_REPLY_RAW: u8 = 0x0E;
const TAG_HOST_REPLY_BIN: u8 = 0x0F;
const TAG_HOST_CALL_BIN: u8 = 0x10;
const TAG_RESET_IDS: u8 = 0x11;

const MAX_INTERNED_IDS: usize = 256;
const MAX_STREAM_ENTRIES: usize = 64;
const MAX_STREAM_TRACK_BYTES: usize = 1024 * 1024;
const MAX_STREAM_TOTAL_BYTES: usize = 2 * 1024 * 1024;
const MAX_JOB_TAILS: usize = 64;
const MAX_JOB_TAIL_BYTES: usize = 128 * 1024;
const MAX_STATUS_KEYS: usize = 128;
const MAX_STATUS_BYTES: usize = 64 * 1024;
const MAX_JOBS: usize = 256;
const MAX_JOB_KEYS: usize = 64;
const MAX_JOBS_BYTES: usize = 512 * 1024;
const MAX_TOOL_START_INTERN_BYTES: usize = 256 * 1024;
const MAX_OVERSIZED_SKIP: usize = 64 * 1024 * 1024;
const MIN_BIN_B64_LEN: usize = 256;

/// Direction of a wire reader, restricting which stateful frame tags are accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    AgentToClient,
    ClientToAgent,
}

#[derive(Default)]
struct StreamTracker {
    /// `None` marks a call whose stream exceeded limits (poisoned; never deduped).
    entries: HashMap<String, Option<String>>,
    total_bytes: usize,
}

impl StreamTracker {
    fn track(&mut self, id: &str, chunk: &str) {
        if let Some(slot) = self.entries.get_mut(id) {
            let Some(buf) = slot.as_mut() else {
                return;
            };
            if buf.len().saturating_add(chunk.len()) <= MAX_STREAM_TRACK_BYTES
                && self.total_bytes.saturating_add(chunk.len()) <= MAX_STREAM_TOTAL_BYTES
            {
                buf.push_str(chunk);
                self.total_bytes += chunk.len();
            } else {
                self.total_bytes = self.total_bytes.saturating_sub(buf.len());
                *slot = None;
            }
            return;
        }
        if self.entries.len() >= MAX_STREAM_ENTRIES {
            return;
        }
        if chunk.len() <= MAX_STREAM_TRACK_BYTES
            && self.total_bytes.saturating_add(chunk.len()) <= MAX_STREAM_TOTAL_BYTES
        {
            self.total_bytes += chunk.len();
            self.entries.insert(id.to_owned(), Some(chunk.to_owned()));
        } else {
            self.entries.insert(id.to_owned(), None);
        }
    }

    fn get(&self, id: &str) -> Option<&str> {
        self.entries.get(id).and_then(|s| s.as_deref())
    }

    fn remove(&mut self, id: &str) -> Option<String> {
        let removed = self.entries.remove(id).flatten();
        if let Some(ref s) = removed {
            self.total_bytes = self.total_bytes.saturating_sub(s.len());
        }
        removed
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

/// Whether a serialized JSON wire line is a live streaming delta eligible for short coalescing.
pub fn is_coalesceable_json(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(r#"{"event":{"Event":{"#) else {
        return false;
    };
    rest.starts_with(r#""Text":"#)
        || rest.starts_with(r#""Thinking":"#)
        || rest.starts_with(r#""ToolCallDelta":"#)
        || rest.starts_with(r#""ToolOutput":"#)
}

/// Hint for the outer transport compressor: whether this encoded frame is predominantly
/// incompressible raw binary (e.g. PNG/JPEG/WebP bytes) that should bypass deflate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncodedHint {
    pub bypass_compress: bool,
}

#[derive(Default)]
pub struct EncoderState {
    ids: HashMap<String, u16>,
    next_id: u16,
    last_status: Option<Map<String, Value>>,
    last_jobs: Option<Vec<Value>>,
    last_job_tail: HashMap<String, String>,
    job_tail_order: VecDeque<String>,
    streamed_args: StreamTracker,
    streamed_out: StreamTracker,
}

impl EncoderState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Emits `TAG_RESET_IDS` into `out` ahead of a frame if the intern table is full, so large or
    /// uncompressed chunks that a size-limited reader may skip never carry the reset command.
    pub(crate) fn maybe_reset_ids(&mut self, out: &mut Vec<u8>) {
        if self.ids.len() >= MAX_INTERNED_IDS {
            self.ids.clear();
            self.next_id = 0;
            self.streamed_args.clear();
            self.streamed_out.clear();
            out.push(TAG_RESET_IDS);
        }
    }

    pub fn encode_json(&mut self, json_line: &str, out: &mut Vec<u8>) -> EncodedHint {
        let Ok(value) = serde_json::from_str::<Value>(json_line) else {
            return self.write_fallback_str(json_line, out);
        };
        self.encode_value(&value, Some(json_line), out)
    }

    pub fn encode_value(&mut self, value: &Value, raw_json: Option<&str>, out: &mut Vec<u8>) -> EncodedHint {
        if let Some(obj) = value.as_object()
            && obj.len() == 1
        {
            if let Some(event) = obj.get("event") {
                if let Some(hint) = self.try_encode_agent_event(event, out) {
                    return hint;
                }
            } else if let Some(reply) = obj.get("hostReply") {
                if let Some(hint) = self.try_encode_host_reply(reply, out) {
                    return hint;
                }
            } else if let Some(host) = obj.get("host")
                && let Some(hint) = self.try_encode_host_call(host, out)
            {
                return hint;
            }
        }
        apply_json_fallback_state(value, &mut self.streamed_args, &mut self.streamed_out);
        match raw_json {
            Some(s) => self.write_fallback_str(s, out),
            None => {
                let s = serde_json::to_string(value).unwrap_or_default();
                self.write_fallback_str(&s, out)
            }
        }
    }

    fn write_fallback_str(&self, s: &str, out: &mut Vec<u8>) -> EncodedHint {
        out.push(TAG_JSON);
        push_str(out, s);
        EncodedHint { bypass_compress: false }
    }

    fn intern(&mut self, id: &str, out: &mut Vec<u8>) -> (bool, u16) {
        if let Some(&idx) = self.ids.get(id) {
            return (false, idx);
        }
        self.maybe_reset_ids(out);
        let idx = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.ids.insert(id.to_owned(), idx);
        (true, idx)
    }

    fn try_encode_agent_event(&mut self, wire_event: &Value, out: &mut Vec<u8>) -> Option<EncodedHint> {
        let ev = wire_event.as_object()?.get("Event")?;
        if let Some(s) = ev.as_str() {
            if s == "BlockEnd" {
                out.push(TAG_BLOCK_END);
                return Some(EncodedHint { bypass_compress: false });
            }
            return None;
        }
        let ev_obj = ev.as_object()?;
        if ev_obj.len() != 1 {
            return None;
        }
        let (variant, body) = ev_obj.iter().next()?;
        match variant.as_str() {
            "Text" => {
                let s = body.as_str()?;
                out.push(TAG_TEXT);
                push_str(out, s);
                Some(EncodedHint { bypass_compress: false })
            }
            "Thinking" => {
                let s = body.as_str()?;
                out.push(TAG_THINKING);
                push_str(out, s);
                Some(EncodedHint { bypass_compress: false })
            }
            "TurnMark" | "TurnEnd" => None,
            "ToolCallDelta" => {
                let m = body.as_object()?;
                if m.len() != 2 {
                    return None;
                }
                let id = m.get("id")?.as_str()?;
                let json = m.get("json")?.as_str()?;
                let (is_new, idx) = self.intern(id, out);
                self.streamed_args.track(id, json);
                out.push(if is_new { TAG_TOOL_CALL_DELTA_NEW } else { TAG_TOOL_CALL_DELTA });
                push_varint(out, idx as usize);
                if is_new {
                    push_str(out, id);
                }
                push_str(out, json);
                Some(EncodedHint { bypass_compress: false })
            }
            "ToolOutput" => {
                let m = body.as_object()?;
                if m.len() != 2 {
                    return None;
                }
                let id = m.get("id")?.as_str()?;
                let chunk = m.get("chunk")?.as_str()?;
                let (is_new, idx) = self.intern(id, out);
                self.streamed_out.track(id, chunk);
                out.push(if is_new { TAG_TOOL_OUTPUT_NEW } else { TAG_TOOL_OUTPUT });
                push_varint(out, idx as usize);
                if is_new {
                    push_str(out, id);
                }
                push_str(out, chunk);
                Some(EncodedHint { bypass_compress: false })
            }
            "ToolStart" => self.encode_tool_start(body.as_object()?, out),
            "ToolEnd" => self.encode_tool_end(body.as_object()?, out),
            "Status" => self.encode_status(body.as_object()?, out),
            "Jobs" => self.encode_jobs(body.as_array()?, out),
            "JobOutput" => self.encode_job_output(body.as_object()?, out),
            _ => None,
        }
    }

    fn encode_tool_start(&mut self, m: &Map<String, Value>, out: &mut Vec<u8>) -> Option<EncodedHint> {
        let id = m.get("id")?.as_str()?;
        let name = m.get("name")?.as_str()?;
        let args = m.get("args")?;
        let builtin = m.get("builtin").and_then(Value::as_bool).unwrap_or(false);
        let has_builtin_key = m.contains_key("builtin");
        let extra = collect_extra(m, &["id", "name", "args", "builtin"]);

        let dedup = self
            .streamed_args
            .get(id)
            .filter(|raw| !raw.is_empty())
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .is_some_and(|parsed| parsed == *args);

        let raw_kv = if !dedup {
            args.as_object().filter(|a| a.len() == 1).and_then(|a| {
                let (k, v) = a.iter().next()?;
                v.as_str().map(|s| (k.as_str(), s))
            })
        } else {
            None
        };
        let args_json = if !dedup && raw_kv.is_none() { Some(serde_json::to_string(args).ok()?) } else { None };
        let extra_json =
            if !extra.is_empty() { Some(serde_json::to_string(&Value::Object(extra)).ok()?) } else { None };

        // Huge un-interned ToolStart falls back to TAG_JSON so skipping an oversized chunk cannot desync ids.
        let payload_size = raw_kv.map_or(0, |(k, v)| k.len() + v.len())
            + args_json.as_ref().map_or(0, String::len)
            + extra_json.as_ref().map_or(0, String::len);
        if payload_size > MAX_TOOL_START_INTERN_BYTES && !self.ids.contains_key(id) {
            return None;
        }

        let (is_new, idx) = self.intern(id, out);
        // If `intern` emitted TAG_RESET_IDS, streamed_args was cleared and dedup cannot apply.
        let dedup = dedup && self.streamed_args.remove(id).is_some();
        let args_json = if !dedup && raw_kv.is_none() && args_json.is_none() {
            Some(serde_json::to_string(args).ok()?)
        } else {
            args_json
        };

        let mut flags = 0u8;
        if builtin {
            flags |= 1 << 0;
        }
        if is_new {
            flags |= 1 << 1;
        }
        if dedup {
            flags |= 1 << 2;
        }
        if raw_kv.is_some() {
            flags |= 1 << 3;
        }
        if extra_json.is_some() {
            flags |= 1 << 4;
        }
        if has_builtin_key {
            flags |= 1 << 5;
        }

        out.push(TAG_TOOL_START);
        out.push(flags);
        push_varint(out, idx as usize);
        if is_new {
            push_str(out, id);
        }
        push_str(out, name);
        if let Some((k, v)) = raw_kv {
            push_str(out, k);
            push_str(out, v);
        } else if let Some(s) = args_json.as_deref() {
            push_str(out, s);
        }
        if let Some(s) = extra_json.as_deref() {
            push_str(out, s);
        }
        Some(EncodedHint { bypass_compress: false })
    }

    fn encode_tool_end(&mut self, m: &Map<String, Value>, out: &mut Vec<u8>) -> Option<EncodedHint> {
        let id = m.get("id")?.as_str()?;
        let name = m.get("name")?.as_str()?;
        let output = m.get("output")?.as_object()?;
        let text = output.get("text")?.as_str()?;
        let is_error = output.get("is_error")?.as_bool()?;
        let display = match output.get("display") {
            Some(Value::String(s)) => Some(s.as_str()),
            Some(Value::Null) | None => None,
            _ => return None,
        };
        let details = output.get("details").filter(|v| !v.is_null());
        let meta = output.get("meta").filter(|v| !v.is_null());
        let images = match output.get("images") {
            Some(Value::Array(arr)) if !arr.is_empty() => Some(arr.as_slice()),
            Some(Value::Array(_)) | None => None,
            _ => return None,
        };
        // Non-empty `changes` falls back to JSON (AgentAdapter clears it on the wire).
        if output.get("changes").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
            return None;
        }
        let outer_extra = collect_extra(m, &["id", "name", "output"]);
        let output_extra =
            collect_extra(output, &["text", "is_error", "display", "details", "meta", "images", "changes"]);
        if !outer_extra.is_empty() || !output_extra.is_empty() {
            return None;
        }

        // Validate and serialize every optional field before mutating encoder state.
        let details_json = details.map(serde_json::to_string).transpose().ok()?;
        let meta_json = meta.map(serde_json::to_string).transpose().ok()?;
        let mut encoded_images: Vec<EncodedImage> = Vec::new();
        let mut raw_image_bytes = 0usize;
        if let Some(imgs) = images {
            for img in imgs {
                let ei = encode_image_val(img)?;
                raw_image_bytes += ei.raw_data.len();
                encoded_images.push(ei);
            }
        }

        let (is_new, idx) = self.intern(id, out);
        let streamed = self.streamed_out.remove(id);
        let (text_suffix, prefix_len) = match &streamed {
            Some(prev) if !prev.is_empty() && text.starts_with(prev.as_str()) => (&text[prev.len()..], prev.len()),
            _ => (text, 0),
        };

        let mut flags = 0u8;
        if is_new {
            flags |= 1 << 0;
        }
        if is_error {
            flags |= 1 << 1;
        }
        if prefix_len > 0 {
            flags |= 1 << 2;
        }
        if display.is_some() {
            flags |= 1 << 3;
        }
        if details_json.is_some() {
            flags |= 1 << 4;
        }
        if meta_json.is_some() {
            flags |= 1 << 5;
        }
        if !encoded_images.is_empty() {
            flags |= 1 << 6;
        }
        if output.contains_key("changes") {
            flags |= 1 << 7;
        }

        out.push(TAG_TOOL_END);
        out.push(flags);
        push_varint(out, idx as usize);
        if is_new {
            push_str(out, id);
        }
        push_str(out, name);
        if prefix_len > 0 {
            push_varint(out, prefix_len);
        }
        push_str(out, text_suffix);
        if let Some(d) = display {
            push_str(out, d);
        }
        if let Some(s) = details_json.as_deref() {
            push_str(out, s);
        }
        if let Some(s) = meta_json.as_deref() {
            push_str(out, s);
        }
        if !encoded_images.is_empty() {
            push_varint(out, encoded_images.len());
            for img in &encoded_images {
                write_encoded_image(img, out);
            }
        }
        let bypass = raw_image_bytes > 0 && raw_image_bytes * 2 >= text_suffix.len();
        Some(EncodedHint { bypass_compress: bypass })
    }

    fn encode_status(&mut self, cur: &Map<String, Value>, out: &mut Vec<u8>) -> Option<EncodedHint> {
        if cur.len() > MAX_STATUS_KEYS || map_byte_size(cur) > MAX_STATUS_BYTES {
            return None;
        }
        let mut flags = 0u8;
        let payload = match &self.last_status {
            Some(prev) => {
                if prev.keys().any(|k| !cur.contains_key(k)) {
                    flags = 1;
                    serde_json::to_string(cur).ok()?
                } else {
                    let mut diff = Map::new();
                    for (k, v) in cur {
                        if prev.get(k) != Some(v) {
                            diff.insert(k.clone(), v.clone());
                        }
                    }
                    serde_json::to_string(&diff).ok()?
                }
            }
            None => {
                flags = 1;
                serde_json::to_string(cur).ok()?
            }
        };
        self.last_status = Some(cur.clone());
        out.push(TAG_STATUS_DELTA);
        out.push(flags);
        push_str(out, &payload);
        Some(EncodedHint { bypass_compress: false })
    }

    fn encode_jobs(&mut self, cur: &[Value], out: &mut Vec<u8>) -> Option<EncodedHint> {
        if cur.len() > MAX_JOBS
            || cur.iter().any(|v| v.as_object().is_some_and(|m| m.len() > MAX_JOB_KEYS))
            || slice_byte_size(cur) > MAX_JOBS_BYTES
        {
            return None;
        }
        let (flags, payload) = match &self.last_jobs {
            Some(prev) if prev.len() == cur.len() => {
                let mut patches = Vec::new();
                let mut ok = true;
                for (idx, (p, c)) in prev.iter().zip(cur).enumerate() {
                    if p == c {
                        continue;
                    }
                    let (Some(pm), Some(cm)) = (p.as_object(), c.as_object()) else {
                        ok = false;
                        break;
                    };
                    if pm.keys().any(|k| !cm.contains_key(k)) {
                        ok = false;
                        break;
                    }
                    let mut diff = Map::new();
                    for (k, v) in cm {
                        if pm.get(k) != Some(v) {
                            diff.insert(k.clone(), v.clone());
                        }
                    }
                    patches.push(Value::Array(vec![Value::from(idx), Value::Object(diff)]));
                }
                if ok {
                    (0u8, serde_json::to_string(&Value::Array(patches)).ok()?)
                } else {
                    (1u8, serde_json::to_string(cur).ok()?)
                }
            }
            _ => (1u8, serde_json::to_string(cur).ok()?),
        };
        self.last_jobs = Some(cur.to_vec());
        out.push(TAG_JOBS_DELTA);
        out.push(flags);
        push_str(out, &payload);
        Some(EncodedHint { bypass_compress: false })
    }

    fn encode_job_output(&mut self, m: &Map<String, Value>, out: &mut Vec<u8>) -> Option<EncodedHint> {
        if m.len() != 2 {
            return None;
        }
        let id = m.get("id")?.as_str()?;
        let tail = m.get("tail")?.as_str()?;
        let delta = if tail.len() <= MAX_JOB_TAIL_BYTES {
            self.last_job_tail.get(id).and_then(|prev| rolling_tail_delta(prev, tail))
        } else {
            None
        };

        if let Some((drop_bytes, append)) = delta {
            out.push(TAG_JOB_OUTPUT_DELTA);
            push_str(out, id);
            push_varint(out, drop_bytes);
            push_str(out, append);
        } else {
            out.push(TAG_JOB_OUTPUT_FULL);
            push_str(out, id);
            push_str(out, tail);
        }

        record_job_tail(&mut self.last_job_tail, &mut self.job_tail_order, id, tail);
        Some(EncodedHint { bypass_compress: false })
    }

    fn try_encode_host_reply(&mut self, reply: &Value, out: &mut Vec<u8>) -> Option<EncodedHint> {
        let m = reply.as_object()?;
        if m.len() != 2 {
            return None;
        }
        let id = m.get("id")?.as_u64()?;
        let res = m.get("result")?.as_object()?;
        if res.len() != 1 {
            return None;
        }
        let ok_val = res.get("Ok")?.as_object()?;

        // Case 1: binary `data_b64` field (`image_bytes`, `read_bytes`).
        if let Some(b64) = ok_val.get("data_b64").and_then(Value::as_str)
            && b64.len() >= MIN_BIN_B64_LEN
            && let Some(raw) = decode_lossless_b64(b64)
        {
            let rest = collect_extra(ok_val, &["data_b64"]);
            let rest_json = serde_json::to_string(&Value::Object(rest)).ok()?;
            out.push(TAG_HOST_REPLY_BIN);
            push_varint_u64(out, id);
            push_str(out, &rest_json);
            push_bytes(out, &raw);
            return Some(EncodedHint { bypass_compress: looks_incompressible(&raw) });
        }

        // Case 2: single large string field (e.g. `{"diff": "..."}`) sent raw unescaped UTF-8.
        if ok_val.len() == 1 {
            let (k, v) = ok_val.iter().next()?;
            if let Some(s) = v.as_str()
                && s.len() >= 128
            {
                out.push(TAG_HOST_REPLY_RAW);
                push_varint_u64(out, id);
                push_str(out, k);
                push_str(out, s);
                return Some(EncodedHint { bypass_compress: false });
            }
        }
        None
    }

    fn try_encode_host_call(&mut self, host: &Value, out: &mut Vec<u8>) -> Option<EncodedHint> {
        let m = host.as_object()?;
        if m.len() != 3 {
            return None;
        }
        let id = m.get("id")?.as_u64()?;
        let call = m.get("call")?.as_str()?;
        let args = m.get("args")?.as_object()?;
        let b64 = args.get("data_b64")?.as_str()?;
        if b64.len() < MIN_BIN_B64_LEN {
            return None;
        }
        let raw = decode_lossless_b64(b64)?;
        let rest = collect_extra(args, &["data_b64"]);
        let rest_json = serde_json::to_string(&Value::Object(rest)).ok()?;
        out.push(TAG_HOST_CALL_BIN);
        push_varint_u64(out, id);
        push_str(out, call);
        push_str(out, &rest_json);
        push_bytes(out, &raw);
        Some(EncodedHint { bypass_compress: looks_incompressible(&raw) })
    }
}

/// Finds `(drop_prefix_bytes, append_slice)` such that `&prev[drop..]` + `append` == `tail`,
/// handling both pure appends (`drop == 0`) and rolling-window shifts (`drop > 0`).
fn rolling_tail_delta<'a>(prev: &str, tail: &'a str) -> Option<(usize, &'a str)> {
    if prev.is_empty() {
        return None;
    }
    if let Some(append) = tail.strip_prefix(prev) {
        return Some((0, append));
    }
    // Check rolling window shift: if a substantial prefix of `tail` appears inside `prev`
    // and matches all the way to the end of `prev`.
    let probe_len = tail.len().min(64);
    if probe_len < 16 {
        return None;
    }
    let probe_end = tail.floor_char_boundary(probe_len);
    if probe_end < 16 {
        return None;
    }
    let probe = &tail[..probe_end];
    let mut search_from = 0;
    while let Some(rel) = prev[search_from..].find(probe) {
        let drop = search_from + rel;
        let overlap = &prev[drop..];
        if let Some(append) = tail.strip_prefix(overlap) {
            // Only worth delta encoding if we actually reuse more than a trivial amount.
            if overlap.len() >= 32 {
                return Some((drop, append));
            }
        }
        search_from = drop + 1;
        while search_from < prev.len() && !prev.is_char_boundary(search_from) {
            search_from += 1;
        }
    }
    None
}

struct EncodedImage {
    mime_type: String,
    bytes: u64,
    blob: String,
    raw_data: Vec<u8>,
    data_is_raw_bin: bool,
    raw_data_str: String,
}

fn encode_image_val(v: &Value) -> Option<EncodedImage> {
    let m = v.as_object()?;
    let extra = collect_extra(m, &["mimeType", "data", "bytes", "blob"]);
    if !extra.is_empty() {
        return None;
    }
    let mime_type = m.get("mimeType")?.as_str()?.to_owned();
    let data = m.get("data")?.as_str()?;
    let bytes = match m.get("bytes") {
        Some(v) => {
            let n = v.as_u64()?;
            if n == 0 {
                return None;
            }
            n
        }
        None => 0,
    };
    let blob = match m.get("blob") {
        Some(v) => {
            let s = v.as_str()?;
            if s.is_empty() {
                return None;
            }
            s.to_owned()
        }
        None => String::new(),
    };
    if data.len() >= MIN_BIN_B64_LEN
        && let Some(raw) = decode_lossless_b64(data)
    {
        return Some(EncodedImage {
            mime_type,
            bytes,
            blob,
            raw_data: raw,
            data_is_raw_bin: true,
            raw_data_str: String::new(),
        });
    }
    Some(EncodedImage {
        mime_type,
        bytes,
        blob,
        raw_data: Vec::new(),
        data_is_raw_bin: false,
        raw_data_str: data.to_owned(),
    })
}

fn write_encoded_image(img: &EncodedImage, out: &mut Vec<u8>) {
    let mut flags = 0u8;
    if img.data_is_raw_bin {
        flags |= 1 << 0;
    }
    if img.bytes > 0 {
        flags |= 1 << 1;
    }
    if !img.blob.is_empty() {
        flags |= 1 << 2;
    }
    out.push(flags);
    push_str(out, &img.mime_type);
    if img.bytes > 0 {
        push_varint_u64(out, img.bytes);
    }
    if !img.blob.is_empty() {
        push_str(out, &img.blob);
    }
    if img.data_is_raw_bin {
        push_bytes(out, &img.raw_data);
    } else {
        push_str(out, &img.raw_data_str);
    }
}

fn decode_lossless_b64(s: &str) -> Option<Vec<u8>> {
    let raw = base64::engine::general_purpose::STANDARD.decode(s).ok()?;
    // Verify canonical standard base64 so re-encoding on decode is byte-for-byte identical.
    if base64::engine::general_purpose::STANDARD.encode(&raw) == s { Some(raw) } else { None }
}

/// Fast magic-header check for already-compressed formats (PNG, JPEG, GIF, WebP, ZIP, GZIP, Zstd).
fn looks_incompressible(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF8")
        || (bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP")
        || bytes.starts_with(&[0x1F, 0x8B])
        || bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04])
        || bytes.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
}

fn collect_extra(m: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    let mut extra = Map::new();
    for (k, v) in m {
        if !known.contains(&k.as_str()) {
            extra.insert(k.clone(), v.clone());
        }
    }
    extra
}

fn apply_json_fallback_state(value: &Value, args: &mut StreamTracker, out: &mut StreamTracker) {
    let Some(ev) = value.get("event").and_then(|e| e.get("Event")).and_then(Value::as_object) else {
        return;
    };
    if ev.contains_key("TurnMark") || ev.contains_key("TurnEnd") {
        args.clear();
        out.clear();
        return;
    }
    if let Some(id) = ev.get("ToolStart").and_then(|t| t.get("id")).and_then(Value::as_str) {
        args.remove(id);
    }
    if let Some(id) = ev.get("ToolEnd").and_then(|t| t.get("id")).and_then(Value::as_str) {
        out.remove(id);
    }
}

fn record_job_tail(map: &mut HashMap<String, String>, order: &mut VecDeque<String>, id: &str, tail: &str) {
    if tail.len() > MAX_JOB_TAIL_BYTES {
        if map.remove(id).is_some() {
            order.retain(|k| k != id);
        }
        return;
    }
    if !map.contains_key(id) {
        if order.len() >= MAX_JOB_TAILS
            && let Some(old) = order.pop_front()
        {
            map.remove(&old);
        }
        order.push_back(id.to_owned());
    }
    map.insert(id.to_owned(), tail.to_owned());
}

fn value_byte_size(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(_) => 16,
        Value::String(s) => s.len() + 2,
        Value::Array(arr) => slice_byte_size(arr),
        Value::Object(m) => map_byte_size(m),
    }
}

fn slice_byte_size(arr: &[Value]) -> usize {
    arr.iter().fold(2usize, |acc, v| acc.saturating_add(value_byte_size(v)).saturating_add(1))
}

fn map_byte_size(m: &Map<String, Value>) -> usize {
    m.iter().fold(2usize, |acc, (k, v)| acc.saturating_add(k.len() + 4).saturating_add(value_byte_size(v)))
}

pub struct DecoderState {
    direction: Direction,
    ids: HashMap<u16, String>,
    last_status: Option<Map<String, Value>>,
    last_jobs: Option<Vec<Value>>,
    last_job_tail: HashMap<String, String>,
    job_tail_order: VecDeque<String>,
    streamed_args: StreamTracker,
    streamed_out: StreamTracker,
}

pub enum DecodeStep {
    NeedMore,
    Value { value: Value, consumed: usize },
    Control { consumed: usize },
    Oversized { consumed: usize },
    Malformed(String),
}

impl DecoderState {
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            ids: HashMap::new(),
            last_status: None,
            last_jobs: None,
            last_job_tail: HashMap::new(),
            job_tail_order: VecDeque::new(),
            streamed_args: StreamTracker::default(),
            streamed_out: StreamTracker::default(),
        }
    }

    pub fn decode_next(&mut self, buf: &[u8], max_frame: usize) -> DecodeStep {
        if buf.is_empty() {
            return DecodeStep::NeedMore;
        }
        let mut r = Cursor::new(buf, max_frame);
        let tag = match r.read_u8() {
            Ok(t) => t,
            Err(CursorErr::Eof) => return DecodeStep::NeedMore,
            Err(CursorErr::Oversized) => return DecodeStep::Oversized { consumed: r.pos },
            Err(CursorErr::Err(e)) => return DecodeStep::Malformed(e),
        };
        let allowed = match self.direction {
            Direction::ClientToAgent => matches!(tag, TAG_JSON | TAG_HOST_CALL_BIN),
            Direction::AgentToClient => tag != TAG_HOST_CALL_BIN,
        };
        if !allowed {
            return DecodeStep::Malformed(format!("wire frame tag 0x{tag:02x} disallowed for {:?}", self.direction));
        }
        let res = match tag {
            TAG_RESET_IDS => {
                self.ids.clear();
                self.streamed_args.clear();
                self.streamed_out.clear();
                return DecodeStep::Control { consumed: r.pos };
            }
            TAG_JSON => self.decode_json(&mut r),
            TAG_TEXT => self.decode_text(&mut r, "Text"),
            TAG_THINKING => self.decode_text(&mut r, "Thinking"),
            TAG_BLOCK_END => Ok(wrap_event(Value::String("BlockEnd".into()))),
            TAG_TOOL_CALL_DELTA_NEW => self.decode_tool_call_delta(&mut r, true),
            TAG_TOOL_CALL_DELTA => self.decode_tool_call_delta(&mut r, false),
            TAG_TOOL_OUTPUT_NEW => self.decode_tool_output(&mut r, true),
            TAG_TOOL_OUTPUT => self.decode_tool_output(&mut r, false),
            TAG_TOOL_START => self.decode_tool_start(&mut r),
            TAG_TOOL_END => self.decode_tool_end(&mut r),
            TAG_STATUS_DELTA => self.decode_status(&mut r),
            TAG_JOBS_DELTA => self.decode_jobs(&mut r),
            TAG_JOB_OUTPUT_DELTA => self.decode_job_output_delta(&mut r),
            TAG_JOB_OUTPUT_FULL => self.decode_job_output_full(&mut r),
            TAG_HOST_REPLY_RAW => self.decode_host_reply_raw(&mut r),
            TAG_HOST_REPLY_BIN => self.decode_host_reply_bin(&mut r),
            TAG_HOST_CALL_BIN => self.decode_host_call_bin(&mut r),
            other => Err(CursorErr::Err(format!("unknown wire frame tag 0x{other:02x}"))),
        };
        match res {
            Ok(value) => DecodeStep::Value { value, consumed: r.pos },
            Err(CursorErr::Eof) => DecodeStep::NeedMore,
            Err(CursorErr::Oversized) => DecodeStep::Oversized { consumed: r.pos },
            Err(CursorErr::Err(e)) => DecodeStep::Malformed(e),
        }
    }

    fn lookup_id(&self, idx: u16) -> Result<String, CursorErr> {
        self.ids.get(&idx).cloned().ok_or_else(|| CursorErr::Err(format!("unknown tool id index {idx}")))
    }

    fn decode_json(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let s = r.read_str()?;
        r.check_oversized()?;
        let v: Value = serde_json::from_str(s).map_err(|e| CursorErr::Err(e.to_string()))?;
        if self.direction == Direction::AgentToClient {
            apply_json_fallback_state(&v, &mut self.streamed_args, &mut self.streamed_out);
        }
        Ok(v)
    }

    fn decode_text(&self, r: &mut Cursor<'_>, variant: &str) -> Result<Value, CursorErr> {
        let s = r.read_str()?;
        r.check_oversized()?;
        let mut inner = Map::new();
        inner.insert(variant.into(), Value::String(s.to_owned()));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_tool_call_delta(&mut self, r: &mut Cursor<'_>, is_new: bool) -> Result<Value, CursorErr> {
        let idx = r.read_tool_idx()?;
        let id = if is_new { r.read_str()?.to_owned() } else { self.lookup_id(idx)? };
        let json = r.read_str()?;
        r.check_oversized()?;
        if is_new {
            self.ids.insert(idx, id.clone());
        }
        self.streamed_args.track(&id, json);
        let mut body = Map::new();
        body.insert("id".into(), Value::String(id));
        body.insert("json".into(), Value::String(json.to_owned()));
        let mut inner = Map::new();
        inner.insert("ToolCallDelta".into(), Value::Object(body));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_tool_output(&mut self, r: &mut Cursor<'_>, is_new: bool) -> Result<Value, CursorErr> {
        let idx = r.read_tool_idx()?;
        let id = if is_new { r.read_str()?.to_owned() } else { self.lookup_id(idx)? };
        let chunk = r.read_str()?;
        r.check_oversized()?;
        if is_new {
            self.ids.insert(idx, id.clone());
        }
        self.streamed_out.track(&id, chunk);
        let mut body = Map::new();
        body.insert("id".into(), Value::String(id));
        body.insert("chunk".into(), Value::String(chunk.to_owned()));
        let mut inner = Map::new();
        inner.insert("ToolOutput".into(), Value::Object(body));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_tool_start(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let flags = r.read_u8()?;
        let builtin = (flags & (1 << 0)) != 0;
        let is_new = (flags & (1 << 1)) != 0;
        let dedup = (flags & (1 << 2)) != 0;
        let raw_kv = (flags & (1 << 3)) != 0;
        let has_extra = (flags & (1 << 4)) != 0;
        let has_builtin_key = (flags & (1 << 5)) != 0;

        let idx = r.read_tool_idx()?;
        let id = if is_new { r.read_str()?.to_owned() } else { self.lookup_id(idx)? };
        let name = r.read_str()?.to_owned();
        let raw_kv_vals =
            if !dedup && raw_kv { Some((r.read_str()?.to_owned(), r.read_str()?.to_owned())) } else { None };
        let raw_args_str = if !dedup && !raw_kv { Some(r.read_str()?) } else { None };
        let raw_extra_str = if has_extra { Some(r.read_str()?) } else { None };
        r.check_oversized()?;

        let args = if dedup {
            let raw = self
                .streamed_args
                .get(&id)
                .ok_or_else(|| CursorErr::Err(format!("missing streamed args for tool {id}")))?;
            serde_json::from_str::<Value>(raw).map_err(|e| CursorErr::Err(e.to_string()))?
        } else if let Some((k, v)) = raw_kv_vals {
            let mut a = Map::new();
            a.insert(k, Value::String(v));
            Value::Object(a)
        } else {
            let raw = raw_args_str.unwrap_or_default();
            serde_json::from_str::<Value>(raw).map_err(|e| CursorErr::Err(e.to_string()))?
        };
        let extra = match raw_extra_str {
            Some(raw) => {
                Some(serde_json::from_str::<Map<String, Value>>(raw).map_err(|e| CursorErr::Err(e.to_string()))?)
            }
            None => None,
        };

        if is_new {
            self.ids.insert(idx, id.clone());
        }
        self.streamed_args.remove(&id);

        let mut body = Map::new();
        body.insert("id".into(), Value::String(id));
        body.insert("name".into(), Value::String(name));
        body.insert("args".into(), args);
        if has_builtin_key {
            body.insert("builtin".into(), Value::Bool(builtin));
        }
        if let Some(extra) = extra {
            for (k, v) in extra {
                body.insert(k, v);
            }
        }
        let mut inner = Map::new();
        inner.insert("ToolStart".into(), Value::Object(body));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_tool_end(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let flags = r.read_u8()?;
        let is_new = (flags & (1 << 0)) != 0;
        let is_error = (flags & (1 << 1)) != 0;
        let has_prefix = (flags & (1 << 2)) != 0;
        let has_display = (flags & (1 << 3)) != 0;
        let has_details = (flags & (1 << 4)) != 0;
        let has_meta = (flags & (1 << 5)) != 0;
        let has_images = (flags & (1 << 6)) != 0;
        let has_changes_key = (flags & (1 << 7)) != 0;

        let idx = r.read_tool_idx()?;
        let id = if is_new { r.read_str()?.to_owned() } else { self.lookup_id(idx)? };
        let name = r.read_str()?.to_owned();
        let prefix_len = if has_prefix { r.read_varint()? } else { 0 };
        let suffix = r.read_str()?;
        let display_str = if has_display { Some(r.read_str()?) } else { None };
        let details_str = if has_details { Some(r.read_str()?) } else { None };
        let meta_str = if has_meta { Some(r.read_str()?) } else { None };
        let mut images = Vec::new();
        if has_images {
            let count = r.read_varint()?;
            if count > 1024 {
                return Err(CursorErr::Err("too many images in tool output".into()));
            }
            for _ in 0..count {
                let img = read_encoded_image(r)?;
                if !r.oversized {
                    images.push(img);
                }
            }
        }
        r.check_oversized()?;

        let text = if prefix_len > 0 {
            let prev = self
                .streamed_out
                .get(&id)
                .ok_or_else(|| CursorErr::Err(format!("missing streamed output for tool {id}")))?;
            if prefix_len > prev.len() || !prev.is_char_boundary(prefix_len) {
                return Err(CursorErr::Err(format!("invalid streamed prefix len {prefix_len}")));
            }
            let total_len = prefix_len.saturating_add(suffix.len());
            if total_len > r.max_frame {
                return Err(CursorErr::Oversized);
            }
            let mut full = String::with_capacity(total_len);
            full.push_str(&prev[..prefix_len]);
            full.push_str(suffix);
            full
        } else {
            suffix.to_owned()
        };
        let display = match display_str {
            Some(s) => Value::String(s.to_owned()),
            None => Value::Null,
        };
        let details = match details_str {
            Some(s) => serde_json::from_str::<Value>(s).map_err(|e| CursorErr::Err(e.to_string()))?,
            None => Value::Null,
        };
        let meta = match meta_str {
            Some(s) => serde_json::from_str::<Value>(s).map_err(|e| CursorErr::Err(e.to_string()))?,
            None => Value::Null,
        };

        if is_new {
            self.ids.insert(idx, id.clone());
        }
        self.streamed_out.remove(&id);

        let mut output = Map::new();
        output.insert("text".into(), Value::String(text));
        output.insert("is_error".into(), Value::Bool(is_error));
        output.insert("display".into(), display);
        output.insert("details".into(), details);
        output.insert("meta".into(), meta);
        if !images.is_empty() {
            output.insert("images".into(), Value::Array(images));
        }
        if has_changes_key {
            output.insert("changes".into(), Value::Array(Vec::new()));
        }

        let mut body = Map::new();
        body.insert("id".into(), Value::String(id));
        body.insert("name".into(), Value::String(name));
        body.insert("output".into(), Value::Object(output));
        let mut inner = Map::new();
        inner.insert("ToolEnd".into(), Value::Object(body));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_status(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let flags = r.read_u8()?;
        let s = r.read_str()?;
        r.check_oversized()?;
        let patch: Map<String, Value> = serde_json::from_str(s).map_err(|e| CursorErr::Err(e.to_string()))?;
        let candidate = if flags == 1 {
            patch
        } else {
            let Some(base) = self.last_status.as_ref() else {
                return Err(CursorErr::Err("status delta before initial status".into()));
            };
            let mut next = base.clone();
            for (k, v) in patch {
                next.insert(k, v);
            }
            next
        };
        if candidate.len() > MAX_STATUS_KEYS || map_byte_size(&candidate) > MAX_STATUS_BYTES {
            return Err(CursorErr::Err("status snapshot exceeds decoder limit".into()));
        }
        self.last_status = Some(candidate.clone());
        let mut inner = Map::new();
        inner.insert("Status".into(), Value::Object(candidate));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_jobs(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let flags = r.read_u8()?;
        let s = r.read_str()?;
        r.check_oversized()?;
        let candidate = if flags == 1 {
            let arr: Vec<Value> = serde_json::from_str(s).map_err(|e| CursorErr::Err(e.to_string()))?;
            if arr.len() > MAX_JOBS || arr.iter().any(|v| v.as_object().is_some_and(|m| m.len() > MAX_JOB_KEYS)) {
                return Err(CursorErr::Err("jobs snapshot exceeds decoder limit".into()));
            }
            arr
        } else {
            let patches: Vec<Value> = serde_json::from_str(s).map_err(|e| CursorErr::Err(e.to_string()))?;
            let Some(base) = self.last_jobs.as_ref() else {
                return Err(CursorErr::Err("jobs delta before initial jobs".into()));
            };
            let mut next = base.clone();
            for patch in patches {
                let Some(pair) = patch.as_array() else {
                    return Err(CursorErr::Err("invalid jobs delta entry".into()));
                };
                if pair.len() != 2 {
                    return Err(CursorErr::Err("invalid jobs delta pair".into()));
                }
                let Some(idx) = pair[0].as_u64().and_then(|n| usize::try_from(n).ok()) else {
                    return Err(CursorErr::Err("invalid jobs delta index".into()));
                };
                let Some(diff) = pair[1].as_object() else {
                    return Err(CursorErr::Err("invalid jobs delta object".into()));
                };
                let Some(target) = next.get_mut(idx).and_then(Value::as_object_mut) else {
                    return Err(CursorErr::Err("jobs delta index out of bounds".into()));
                };
                for (k, v) in diff {
                    target.insert(k.clone(), v.clone());
                }
                if target.len() > MAX_JOB_KEYS {
                    return Err(CursorErr::Err("job entry exceeds key limit".into()));
                }
            }
            next
        };
        if slice_byte_size(&candidate) > MAX_JOBS_BYTES {
            return Err(CursorErr::Err("jobs snapshot exceeds byte limit".into()));
        }
        self.last_jobs = Some(candidate.clone());
        let mut inner = Map::new();
        inner.insert("Jobs".into(), Value::Array(candidate));
        Ok(wrap_event(Value::Object(inner)))
    }

    fn decode_job_output_delta(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let id = r.read_str()?.to_owned();
        let drop = r.read_varint()?;
        let append = r.read_str()?;
        r.check_oversized()?;
        let prev = self
            .last_job_tail
            .get(&id)
            .ok_or_else(|| CursorErr::Err(format!("job output delta before full tail for {id}")))?;
        if drop > prev.len() || !prev.is_char_boundary(drop) {
            return Err(CursorErr::Err(format!("invalid job output drop {drop}")));
        }
        let next_len = (prev.len() - drop).saturating_add(append.len());
        if next_len > MAX_JOB_TAIL_BYTES {
            return Err(CursorErr::Err(format!("job output tail exceeds {MAX_JOB_TAIL_BYTES} byte limit")));
        }
        if next_len > r.max_frame {
            return Err(CursorErr::Oversized);
        }
        let mut next = String::with_capacity(next_len);
        next.push_str(&prev[drop..]);
        next.push_str(append);
        record_job_tail(&mut self.last_job_tail, &mut self.job_tail_order, &id, &next);
        Ok(job_output_value(id, next))
    }

    fn decode_job_output_full(&mut self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let id = r.read_str()?.to_owned();
        let tail = r.read_str()?.to_owned();
        r.check_oversized()?;
        record_job_tail(&mut self.last_job_tail, &mut self.job_tail_order, &id, &tail);
        Ok(job_output_value(id, tail))
    }

    fn decode_host_reply_raw(&self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let id = r.read_varint_u64()?;
        let key = r.read_str()?.to_owned();
        let val = r.read_str()?.to_owned();
        r.check_oversized()?;
        let mut ok_obj = Map::new();
        ok_obj.insert(key, Value::String(val));
        Ok(host_reply_ok(id, Value::Object(ok_obj)))
    }

    fn decode_host_reply_bin(&self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let id = r.read_varint_u64()?;
        let rest_json = r.read_str()?;
        let raw = r.read_bytes()?;
        r.check_oversized()?;
        let mut ok_obj: Map<String, Value> =
            serde_json::from_str(rest_json).map_err(|e| CursorErr::Err(e.to_string()))?;
        ok_obj.insert("data_b64".into(), Value::String(base64::engine::general_purpose::STANDARD.encode(raw)));
        Ok(host_reply_ok(id, Value::Object(ok_obj)))
    }

    fn decode_host_call_bin(&self, r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
        let id = r.read_varint_u64()?;
        let call = r.read_str()?.to_owned();
        let rest_json = r.read_str()?;
        let raw = r.read_bytes()?;
        r.check_oversized()?;
        let mut args: Map<String, Value> =
            serde_json::from_str(rest_json).map_err(|e| CursorErr::Err(e.to_string()))?;
        args.insert("data_b64".into(), Value::String(base64::engine::general_purpose::STANDARD.encode(raw)));
        let mut inner = Map::new();
        inner.insert("id".into(), Value::from(id));
        inner.insert("call".into(), Value::String(call));
        inner.insert("args".into(), Value::Object(args));
        let mut root = Map::new();
        root.insert("host".into(), Value::Object(inner));
        Ok(Value::Object(root))
    }
}

fn read_encoded_image(r: &mut Cursor<'_>) -> Result<Value, CursorErr> {
    let flags = r.read_u8()?;
    let data_is_raw_bin = (flags & (1 << 0)) != 0;
    let has_bytes = (flags & (1 << 1)) != 0;
    let has_blob = (flags & (1 << 2)) != 0;
    let mime_type = r.read_str()?.to_owned();
    let bytes = if has_bytes { r.read_varint_u64()? } else { 0 };
    let blob = if has_blob { r.read_str()?.to_owned() } else { String::new() };
    let data = if data_is_raw_bin {
        let raw = r.read_bytes()?;
        if r.oversized { String::new() } else { base64::engine::general_purpose::STANDARD.encode(raw) }
    } else {
        r.read_str()?.to_owned()
    };
    if r.oversized {
        return Ok(Value::Null);
    }
    let mut obj = Map::new();
    obj.insert("data".into(), Value::String(data));
    obj.insert("mimeType".into(), Value::String(mime_type));
    if bytes > 0 {
        obj.insert("bytes".into(), Value::from(bytes));
    }
    if !blob.is_empty() {
        obj.insert("blob".into(), Value::String(blob));
    }
    Ok(Value::Object(obj))
}

fn wrap_event(agent_event: Value) -> Value {
    let mut wire = Map::new();
    wire.insert("Event".into(), agent_event);
    let mut root = Map::new();
    root.insert("event".into(), Value::Object(wire));
    Value::Object(root)
}

fn job_output_value(id: String, tail: String) -> Value {
    let mut body = Map::new();
    body.insert("id".into(), Value::String(id));
    body.insert("tail".into(), Value::String(tail));
    let mut inner = Map::new();
    inner.insert("JobOutput".into(), Value::Object(body));
    wrap_event(Value::Object(inner))
}

fn host_reply_ok(id: u64, ok_val: Value) -> Value {
    let mut res = Map::new();
    res.insert("Ok".into(), ok_val);
    let mut reply = Map::new();
    reply.insert("id".into(), Value::from(id));
    reply.insert("result".into(), Value::Object(res));
    let mut root = Map::new();
    root.insert("hostReply".into(), Value::Object(reply));
    Value::Object(root)
}

pub(crate) fn push_varint(buf: &mut Vec<u8>, v: usize) {
    push_varint_u64(buf, v as u64);
}

pub(crate) fn push_varint_u64(buf: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        buf.push((v as u8) | 0x80);
        v >>= 7;
    }
    buf.push(v as u8);
}

fn push_str(buf: &mut Vec<u8>, s: &str) {
    push_bytes(buf, s.as_bytes());
}

fn push_bytes(buf: &mut Vec<u8>, b: &[u8]) {
    push_varint(buf, b.len());
    buf.extend_from_slice(b);
}

pub(crate) fn read_varint_u64(buf: &[u8]) -> Result<(u64, usize), CursorErr> {
    let mut val = 0u64;
    let mut shift = 0u32;
    for (i, &b) in buf.iter().enumerate() {
        if i == 9 && b > 1 {
            return Err(CursorErr::Err("varint overflow".into()));
        }
        val |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok((val, i + 1));
        }
        shift += 7;
    }
    Err(CursorErr::Eof)
}

#[derive(Debug)]
pub(crate) enum CursorErr {
    Eof,
    Oversized,
    Err(String),
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
    max_frame: usize,
    oversized: bool,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8], max_frame: usize) -> Self {
        Self { buf, pos: 0, max_frame, oversized: false }
    }

    fn check_oversized(&self) -> Result<(), CursorErr> {
        if self.oversized || self.pos > self.max_frame { Err(CursorErr::Oversized) } else { Ok(()) }
    }

    fn read_u8(&mut self) -> Result<u8, CursorErr> {
        let &b = self.buf.get(self.pos).ok_or(CursorErr::Eof)?;
        self.pos += 1;
        Ok(b)
    }

    fn read_varint_u64(&mut self) -> Result<u64, CursorErr> {
        let (v, n) = read_varint_u64(&self.buf[self.pos..])?;
        self.pos += n;
        Ok(v)
    }

    fn read_varint(&mut self) -> Result<usize, CursorErr> {
        let v = self.read_varint_u64()?;
        usize::try_from(v).map_err(|_| CursorErr::Err("length overflow".into()))
    }

    fn read_tool_idx(&mut self) -> Result<u16, CursorErr> {
        let idx = self.read_varint()?;
        if idx >= MAX_INTERNED_IDS {
            return Err(CursorErr::Err(format!("tool id index {idx} exceeds limit {MAX_INTERNED_IDS}")));
        }
        Ok(idx as u16)
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], CursorErr> {
        let len = self.read_varint()?;
        let hard_cap = self.max_frame.max(MAX_OVERSIZED_SKIP);
        if len > hard_cap {
            return Err(CursorErr::Err(format!("wire frame exceeds {hard_cap} byte limit")));
        }
        let end = self.pos.checked_add(len).ok_or_else(|| CursorErr::Err("length overflow".into()))?;
        if end > self.buf.len() {
            return Err(CursorErr::Eof);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        if len > self.max_frame || self.pos > self.max_frame {
            self.oversized = true;
            return Ok(&[]);
        }
        Ok(slice)
    }

    fn read_str(&mut self) -> Result<&'a str, CursorErr> {
        let b = self.read_bytes()?;
        if self.oversized {
            return Ok("");
        }
        std::str::from_utf8(b).map_err(|e| CursorErr::Err(format!("invalid utf-8: {e}")))
    }
}

/// Shared preset dictionary for `deflate-v1` (raw deflate, max 32 KiB).
/// Both ends load this identical byte slice into `flate2` before the first compressed chunk.
pub(crate) const WIRE_DICT: &[u8] = concat!(
    r#"{"event":{"Event":{"Text":""}}}"#,
    r#"{"event":{"Event":{"Thinking":""}}}"#,
    r#"{"event":{"Event":"BlockEnd"}}"#,
    r#"{"event":{"Event":{"ToolCallStart":{"id":"call_","name":"","builtin":true}}}}"#,
    r#"{"event":{"Event":{"ToolCallDelta":{"id":"call_","json":""}}}}"#,
    r#"{"event":{"Event":{"ToolStart":{"id":"call_","name":"","args":{},"builtin":true}}}}"#,
    r#"{"event":{"Event":{"ToolOutput":{"id":"call_","chunk":""}}}}"#,
    r#"{"event":{"Event":{"ToolEnd":{"id":"call_","name":"","output":{"text":"","is_error":false,"display":null,"details":null,"meta":null,"changes":[]}}}}}"#,
    r#"{"hostReply":{"id":1,"result":{"Ok":{"rows":[],"next_cursor":null}}}}"#,
    r#"{"host":{"id":1,"call":"","args":{}}}"#,
    r#"{"pushed":{"name":"session_snapshot","data":{"blocks":[],"earlier":null,"preview":""}}}"#,
    r#""model_id":"anthropic/claude-","model_name":"","reasoning":true,"thinking":"high","subscription":true,"native":false,"native_keyless":false,"chatgpt_plan":false,"mode":null,"context_tokens":,"context_window":200000,"cost":,"tokens_in":,"tokens_out":,"title":,"session_path":"/.mu/sessions/","local_dir":,"git":{"branch":"","staged":0,"dirty":0,"untracked":0,"ahead":0,"behind":0},"usage":{"provider":"anthropic","windows":[{"label":"5h","used_percent":,"resets_in":{"secs":,"nanos":0}},{"label":"7d","used_percent":,"resets_in":{"secs":,"nanos":0}}]},"permissions":"yolo","cache":{"input":,"cache_read":,"cache_write":0,"at_ms":,"changed":null},"repo":{"host":"github.com","owner":"","name":""},"pr_links":[]"#,
    r#""observation":{"state":"current","version":,"tokens":{"archive_now":"","unarchive":"","accept":"","dismiss":"","archive_after":"","cancel_archive":""}},"group":"idle","group":"archived","group":"working","group":"needs_you","modified":,"cwd":"","path":"","id":"","jsonl""#,
    r#"{"TurnMark":{"leaf":""}}{"TurnStart"}{"TurnEnd":{"aborted":false}}{"Timing":{"Turn":{"started_ms":,"duration_ms":}}}{"Timing":{"Tool":{"id":"","started_ms":,"duration_ms":}}}{"UserPrompt":{"text":"","command":null}}{"CaughtUp"}{"Role":{"control":true,"controller":null}}"#,
    r#""File":{"path":"","tag":"","plan":false,"lines":}"Bash":{"output_end":,"exit_code":0,"wall_ms":,"artifact":null,"spill_note":null}"Search":{"what":"matches","n":}"#,
    r#""name":"","agent":"task","tools":0,"last":"","state":"Running","state":"Done","kind":"Subagent","kind":"Bash","task":"","started":{"secs_since_epoch":,"nanos_since_epoch":0},"ended":null,"delivered":false,"note":null,"session":,"model":,"ports":[],"call":,"result_line":null"#,
    r#"pub fn pub struct pub enum impl match self Self Result Option Some None Ok Err String Vec HashMap BTreeMap Arc Mutex tokio async await mut ref let const use crate super mod where for while loop return break continue true false "#,
    r#"fn new(&self, &mut self, -> Result< -> Option< -> Self -> bool -> usize -> String #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] #[serde(default, skip_serializing_if = "Option::is_none")] "#,
    r#"import export function const return interface type class async await Promise undefined null string number boolean "#,
    r#"def class self None True False import from return if else elif for in while try except raise with as lambda "#,
    r#"the and that with this from have will your into when what which there their about would could should been were they them these those than then also just only more some other such each into over after before under between through without because while where "#,
    r#"@@:open @@:find @@:rep --- a/ +++ b/ @@ - + \n\n  "#,
)
.as_bytes();
