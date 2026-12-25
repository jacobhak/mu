//! Opt-in, local diagnostics for a refused Anthropic Messages request.

use super::types::Auth;
use mu_base::message::{Message, now_ms};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) struct RefusalDump {
    request: Value,
    credential: Option<String>,
    started: Instant,
    events: Vec<Value>,
}

impl RefusalDump {
    pub(crate) fn new(request: Value, auth: &Auth) -> Self {
        let credential = match auth {
            Auth::Bearer(key) | Auth::XApiKey(key) if !key.is_empty() => Some(key.clone()),
            _ => None,
        };
        Self { request, credential, started: Instant::now(), events: Vec::new() }
    }

    /// Records protocol labels and counts, never arbitrary strings from the wire.
    pub(crate) fn event(&mut self, v: &Value) {
        let mut row = json!({
            "elapsed_ms": self.started.elapsed().as_millis() as u64,
            "event": protocol(&v["type"], &["message_start", "content_block_start", "content_block_delta",
                "content_block_stop", "message_delta", "message_stop", "ping", "error"]).unwrap_or("unknown"),
        });
        let d = &v["delta"];
        for (key, value, allowed) in [
            (
                "block",
                &v["content_block"]["type"],
                &["text", "thinking", "redacted_thinking", "tool_use", "server_tool_use"][..],
            ),
            ("delta", &d["type"], &["text_delta", "thinking_delta", "signature_delta", "input_json_delta"]),
            ("stop_reason", &d["stop_reason"], &["end_turn", "tool_use", "max_tokens", "refusal", "sensitive"]),
            ("category", &d["stop_details"]["category"], &["reasoning_extraction"]),
        ] {
            if let Some(label) = protocol(value, allowed) {
                row[key] = label.into();
            }
        }
        if let Some(index) = v["index"].as_u64() {
            row["index"] = index.into();
        }
        let u = if v["usage"].is_object() { &v["usage"] } else { &v["message"]["usage"] };
        for key in ["input_tokens", "output_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"] {
            if let Some(n) = u[key].as_u64() {
                row[key] = n.into();
            }
        }
        let chars: usize =
            ["text", "thinking", "partial_json", "signature"].iter().filter_map(|k| d[k].as_str()).map(str::len).sum();
        if chars > 0 {
            row["bytes"] = chars.into();
        }
        self.events.push(row);
    }

    pub(crate) fn save(self, reply: &Message) -> std::io::Result<PathBuf> {
        let dir = mu_common::paths::mu_home().join("logs").join("refusals");
        let ts = now_ms();
        let path = dir.join(format!("{ts}-{}.json", uuid::Uuid::new_v4()));
        let mut payload = json!({"ts": ts, "request": self.request, "reply": reply, "events": self.events});
        redact_fields(&mut payload);
        let mut text = serde_json::to_string_pretty(&payload)?;
        if let Some(key) = self.credential {
            let quoted = serde_json::to_string(&key)?;
            text = text.replace(&quoted[1..quoted.len() - 1], "[redacted]");
        }
        let text = mu_base::secrets::redact_keys(&text);
        // If a key coincides with JSON syntax (e.g. a one-character dummy key), fail closed.
        serde_json::from_str::<Value>(&text)?;
        mu_common::fs::write_private(&path, text.as_bytes())?;
        prune(&dir, &path);
        Ok(path)
    }
}

fn protocol<'a>(v: &Value, allowed: &'a [&str]) -> Option<&'a str> {
    let label = v.as_str()?;
    allowed.iter().copied().find(|&l| l == label)
}

fn redact_fields(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(redact_fields),
        Value::Object(o) => {
            if o.get("type").and_then(Value::as_str) == Some("base64")
                && let Some(data) = o.get_mut("data")
            {
                *data = "[redacted]".into();
            }
            for (k, value) in o {
                let field = k.to_ascii_lowercase().replace('-', "_");
                if matches!(
                    field.as_str(),
                    "key"
                        | "api_key"
                        | "x_api_key"
                        | "authorization"
                        | "cookie"
                        | "password"
                        | "secret"
                        | "token"
                        | "access_token"
                        | "refresh_token"
                        | "fallback_credit_token"
                ) {
                    *value = "[redacted]".into();
                } else {
                    redact_fields(value);
                }
            }
        }
        _ => {}
    }
}

fn prune(dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut total = 0;
    for (modified, len, path) in files {
        if path != keep && (total + len > MAX_BYTES || modified.elapsed().is_ok_and(|age| age > MAX_AGE)) {
            let _ = std::fs::remove_file(path);
        } else {
            total += len;
        }
    }
}
