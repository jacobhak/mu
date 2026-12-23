//! Drops old images in batches to reduce request size and avoid frequent cache invalidations.
//! The session retains the full history.

use super::wire::openai_responses::shares_prompt_cache_head;
use mu_base::events::CACHE_TTL_MS;
use mu_base::message::{Block, Image, Message};
use mu_base::models::ModelSpec;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

/// Allowance for fields and JSON overhead not included in the size estimate.
const ENVELOPE_BYTES: u64 = 64_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Limits {
    count: usize,
    /// Base64 bytes of all images in one request.
    bytes: Option<u64>,
    /// The largest request body accepted.
    body: Option<u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Request {
    /// `[images] eviction_step`.
    pub step_percent: u32,
    /// Identifies the compacted prefix so evictions can reset when it changes.
    pub epoch: u64,
    pub now: Instant,
    /// The provider is reached at an endpoint of the user's own.
    pub rerouted: bool,
    /// The system prompt and tools, which share the body limit with the messages.
    pub head_bytes: usize,
}

/// The provider's own API has its own limits; a gateway or a stand-in keeps the generic ones.
fn limits(model: &ModelSpec, rerouted: bool) -> Limits {
    let count = |count| Limits { count, bytes: None, body: None };
    let official = model.native && !rerouted;
    match model.provider.as_str() {
        "anthropic" if official => Limits {
            count: if model.context_window <= 200_000 { 100 } else { 600 },
            bytes: Some(120_000_000),
            body: Some(128_000_000),
        },
        "openai-chatgpt" if official => Limits { count: 2000, bytes: Some(24_000_000), body: None },
        "openai" | "openai-codex" | "openai-chatgpt" | "google" | "google-vertex" => count(200),
        "anthropic" | "amazon-bedrock" | "openrouter" | "stencil" => count(90),
        "xai" | "xai-oauth" => count(60),
        "cursor" if model.wire_id == "default" || model.wire_id.contains("claude") => count(20),
        "cursor" => count(60),
        "devin" if model.wire_id.contains("claude") => count(20),
        "devin" => count(40),
        "umans" => count(10),
        _ => count(5),
    }
}

/// `excess` rounded up to steps of `percent` of `budget`; 0 percent drops exactly the excess.
fn stepped(excess: u64, budget: u64, percent: u32) -> u64 {
    let step = (budget.saturating_mul(u64::from(percent)) / 100).max(1);
    excess.div_ceil(step).saturating_mul(step)
}

/// How long after a request its prompt cache may still hold the conversation.
fn cache_lifetime(model: &ModelSpec) -> Duration {
    if shares_prompt_cache_head(model) {
        Duration::from_secs(30 * 60)
    } else {
        Duration::from_millis(CACHE_TTL_MS.unsigned_abs())
    }
}

#[derive(Debug, Default)]
struct Scope {
    epoch: u64,
    sent: Option<Instant>,
    evicted: HashSet<String>,
}

/// The images already dropped for each model. While its prompt cache is warm, a later request with
/// fewer images must not bring one back: that would rewrite the cached prompt from it.
#[derive(Debug, Default)]
pub struct ImageEvictions {
    scopes: HashMap<String, Scope>,
}

struct Live {
    message: String,
    key: String,
    bytes: u64,
}

impl ImageEvictions {
    /// Applies evictions to the outgoing copy. Resets them on compaction or cache expiry, when
    /// preserving the previous prefix no longer helps.
    pub fn apply(&mut self, messages: &mut [Message], model: &ModelSpec, request: &Request) {
        if !model.images || model.compat.as_ref().is_some_and(|c| c.strip_image_input) {
            return;
        }
        let scope = self.scopes.entry(model.id.clone()).or_default();
        let cold = scope.sent.is_some_and(|at| request.now.saturating_duration_since(at) >= cache_lifetime(model));
        if scope.epoch != request.epoch || cold {
            scope.evicted.clear();
        }
        scope.epoch = request.epoch;
        scope.sent = Some(request.now);
        let evicted = &mut scope.evicted;
        let step_percent = request.step_percent;
        let limits = limits(model, request.rerouted);
        let mut present = HashSet::new();
        // Preserve history order so the oldest remaining images are dropped first.
        let mut live = Vec::new();
        for m in messages.iter() {
            let Some((message, content)) = imaged(m) else { continue };
            for block in content {
                let Block::Image(img) = block else { continue };
                let key = image_key(&message, img);
                if !evicted.contains(&key) {
                    let bytes = limits.bytes.map_or(0, |_| inline_bytes(img));
                    live.push(Live { message: message.clone(), key, bytes });
                }
            }
            present.insert(message);
        }
        evicted.retain(|k| k.rsplit_once('#').is_some_and(|(message, _)| present.contains(message)));

        let over = live.len().saturating_sub(limits.count) as u64;
        let drop = (stepped(over, limits.count as u64, step_percent) as usize).min(live.len());
        let kept = live.split_off(drop);
        evicted.extend(live.into_iter().map(|l| l.key));
        if let Some(budget) = limits.bytes {
            let mut total: u64 = kept.iter().map(|l| l.bytes).sum();
            // The body limit can leave less room for images than the image budget allows.
            let room = limits.body.filter(|_| total > 0).map(|limit| {
                limit.saturating_sub(ENVELOPE_BYTES + request.head_bytes as u64 + message_bytes(messages))
            });
            let budget = room.map_or(budget, |room| budget.min(room));
            if total > budget {
                let spared = room.map_or_else(HashSet::new, |room| newest(messages, &kept, room));
                let target = total.saturating_sub(stepped(total - budget, budget, step_percent));
                for l in kept {
                    if total <= target {
                        break;
                    }
                    if l.bytes > 0 && !spared.contains(&l.message) {
                        total -= l.bytes;
                        evicted.insert(l.key);
                    }
                }
            }
        }
        if evicted.is_empty() {
            return;
        }
        for m in messages {
            let (message, content) = match m {
                Message::User { content, timestamp, .. } => (format!("user:{timestamp}"), content),
                Message::ToolResult { content, tool_call_id, .. } => (format!("toolResult:{tool_call_id}"), content),
                Message::Assistant { .. } => continue,
            };
            let before = content.len();
            content.retain(|b| !matches!(b, Block::Image(img) if evicted.contains(&image_key(&message, img))));
            let dropped = before - content.len();
            if dropped == 0 {
                continue;
            }
            content.push(Block::text(if content.is_empty() {
                "[image omitted: provider image limit]".to_string()
            } else {
                format!("[{dropped} image{} omitted: provider image limit]", if dropped == 1 { "" } else { "s" })
            }));
        }
    }
}

/// The bytes `messages` put in a request body besides their image data.
fn message_bytes(messages: &[Message]) -> u64 {
    let inline: usize = messages
        .iter()
        .filter_map(imaged)
        .flat_map(|(_, content)| content)
        .filter_map(|b| match b {
            Block::Image(i) => Some(i.data.len()),
            _ => None,
        })
        .sum();
    serde_json::to_vec(messages).map_or(0, |v| v.len().saturating_sub(inline) as u64)
}

/// Spares images from the latest prompt and latest image-bearing tool result when they fit the
/// body limit, even if they exceed the image budget.
fn newest(messages: &[Message], live: &[Live], room: u64) -> HashSet<String> {
    let size = |key: &str| live.iter().filter(|l| l.message == key).map(|l| l.bytes).sum::<u64>();
    let (mut user, mut result, mut used) = (false, false, 0);
    let mut spared = HashSet::new();
    for m in messages.iter().rev() {
        let Some((key, _)) = imaged(m) else { continue };
        let seen = match m {
            Message::User { .. } => &mut user,
            _ => &mut result,
        };
        let bytes = size(&key);
        // A tool result without images does not count as the newest with them.
        if *seen || (bytes == 0 && matches!(m, Message::ToolResult { .. })) {
            continue;
        }
        *seen = true;
        if bytes > 0 && used + bytes <= room {
            used += bytes;
            spared.insert(key);
        }
    }
    spared
}

/// Assistant reply images are not sent back to the provider.
fn imaged(m: &Message) -> Option<(String, &[Block])> {
    match m {
        Message::User { content, timestamp, .. } => Some((format!("user:{timestamp}"), content)),
        Message::ToolResult { content, tool_call_id, .. } => Some((format!("toolResult:{tool_call_id}"), content)),
        Message::Assistant { .. } => None,
    }
}

/// Uses image content because pruning changes block positions.
fn image_key(message: &str, img: &Image) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    img.data.hash(&mut h);
    format!("{message}#{:x}", h.finish())
}

/// The base64 length the request will carry; a blob that is gone is sent as a note.
fn inline_bytes(img: &Image) -> u64 {
    if mu_base::image::blob_hash(&img.data).is_none() {
        return img.data.len() as u64;
    }
    mu_base::image::blob_file(&img.data).and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len().div_ceil(3) * 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model that takes 10 images, so a 25% step is 2.
    fn model(id: &str) -> ModelSpec {
        ModelSpec::gateway(id, 200_000, 32_000)
    }

    fn images(range: std::ops::Range<i64>) -> Vec<Message> {
        range
            .map(|n| Message::User {
                content: vec![Block::Image(Image {
                    data: format!("img{n}"),
                    mime_type: "image/png".into(),
                    ..Default::default()
                })],
                timestamp: n,
                synthetic: false,
                command: None,
            })
            .collect()
    }

    fn request(epoch: u64) -> Request {
        Request { step_percent: 25, epoch, now: Instant::now(), rerouted: false, head_bytes: 0 }
    }

    fn sent(evictions: &mut ImageEvictions, mut messages: Vec<Message>, model: &ModelSpec, epoch: u64) -> Vec<String> {
        evictions.apply(&mut messages, model, &request(epoch));
        messages
            .iter()
            .flat_map(|m| imaged(m).map_or(&[][..], |(_, c)| c))
            .filter_map(|b| match b {
                Block::Image(i) => Some(i.data.clone()),
                _ => None,
            })
            .collect()
    }

    fn named(range: std::ops::Range<i64>) -> Vec<String> {
        range.map(|n| format!("img{n}")).collect()
    }

    #[test]
    fn nothing_changes_at_the_limit() {
        let mut messages = images(0..10);
        let before = serde_json::to_value(&messages).unwrap();
        ImageEvictions::default().apply(&mut messages, &model("umans/m"), &request(0));
        assert_eq!(serde_json::to_value(&messages).unwrap(), before);
    }

    #[test]
    fn the_oldest_are_dropped_a_batch_at_a_time_and_a_note_takes_their_place() {
        let mut evictions = ImageEvictions::default();
        let m = model("umans/m");
        assert_eq!(sent(&mut evictions, images(0..11), &m, 0), named(2..11));
        assert_eq!(sent(&mut evictions, images(0..12), &m, 0), named(2..12), "the sent prefix stays put");
        assert_eq!(sent(&mut evictions, images(0..13), &m, 0), named(4..13));

        let mut messages = images(0..11);
        ImageEvictions::default().apply(&mut messages, &m, &request(0));
        assert!(matches!(&messages[0], Message::User { content, .. }
            if matches!(&content[..], [Block::Text { text }] if text == "[image omitted: provider image limit]")));
    }

    #[test]
    fn a_zero_step_drops_only_the_excess() {
        let mut messages = images(0..11);
        ImageEvictions::default().apply(&mut messages, &model("umans/m"), &Request { step_percent: 0, ..request(0) });
        assert_eq!(messages.iter().filter(|m| m.image_stats().0 > 0).count(), 10);
    }

    #[test]
    fn evicted_images_stay_out_until_the_prefix_is_rewritten_and_are_per_model() {
        let mut evictions = ImageEvictions::default();
        let m = model("umans/m");
        sent(&mut evictions, images(0..11), &m, 0);
        assert_eq!(sent(&mut evictions, images(0..5), &m, 0), named(2..5), "fewer images bring none back");
        assert_eq!(sent(&mut evictions, images(0..5), &model("umans/other"), 0), named(0..5));
        assert_eq!(sent(&mut evictions, images(0..5), &m, 0), named(2..5), "switching back");
        assert_eq!(sent(&mut evictions, images(0..5), &m, 1), named(0..5), "after compaction");
    }

    #[test]
    fn a_cache_gone_cold_forgets_the_evictions() {
        let m = model("umans/m");
        let start = Instant::now();
        let mut evictions = ImageEvictions::default();
        let mut left = |n, at| {
            let mut messages = images(0..n);
            evictions.apply(&mut messages, &m, &Request { now: start + at, ..request(0) });
            messages.iter().filter(|m| m.image_stats().0 > 0).count()
        };
        assert_eq!(left(11, Duration::ZERO), 9);
        let almost = Duration::from_secs(299);
        assert_eq!(left(5, almost), 3, "still warm");
        assert_eq!(left(5, almost + Duration::from_secs(299)), 3, "each request keeps it warm");
        assert_eq!(left(5, almost + Duration::from_secs(299 + 300)), 5);
    }

    fn sized(sizes: &[usize]) -> Vec<Message> {
        let mut messages = images(0..sizes.len() as i64);
        for (msg, size) in messages.iter_mut().zip(sizes) {
            let Message::User { content, .. } = msg else { unreachable!() };
            let Block::Image(img) = &mut content[0] else { unreachable!() };
            img.data = "A".repeat(*size);
        }
        messages
    }

    fn native_anthropic() -> ModelSpec {
        let mut m = ModelSpec::gateway("anthropic/claude", 1_000_000, 32_000);
        m.native = true;
        m
    }

    fn kept(messages: &[Message]) -> Vec<bool> {
        messages.iter().map(|m| m.image_stats().0 > 0).collect()
    }

    #[test]
    fn anthropics_body_limit_counts_the_rest_of_the_request() {
        let m = native_anthropic();
        // 100 MB of images is within the image budget, but not beside 40 MB of prompt and tools.
        let mut messages = sized(&[50_000_000, 50_000_000]);
        ImageEvictions::default().apply(&mut messages, &m, &request(0));
        assert_eq!(kept(&messages), [true, true]);
        let mut messages = sized(&[50_000_000, 50_000_000]);
        let big = Request { head_bytes: 40_000_000, ..request(0) };
        ImageEvictions::default().apply(&mut messages, &m, &big);
        assert_eq!(kept(&messages), [false, true]);
    }

    #[test]
    fn the_newest_image_is_kept_past_the_budget_while_the_body_holds_it() {
        let mut messages = sized(&[1_000_000, 125_000_000]);
        ImageEvictions::default().apply(&mut messages, &native_anthropic(), &request(0));
        assert_eq!(kept(&messages), [false, true]);
        let mut messages = sized(&[1_000_000, 129_000_000]);
        ImageEvictions::default().apply(&mut messages, &native_anthropic(), &request(0));
        assert_eq!(kept(&messages), [false, false], "it does not fit the body at all");
    }

    #[test]
    fn the_byte_budget_drops_in_batches_too() {
        let mut m = ModelSpec::gateway("openai-chatgpt/m", 200_000, 32_000);
        m.native = true;
        // 5 images of 5 MB against 24 MB: 1 MB over rounds up to a 6 MB step, so two go.
        let big = "A".repeat(5_000_000);
        let mut messages = images(0..5);
        for msg in &mut messages {
            let Message::User { content, .. } = msg else { unreachable!() };
            let Block::Image(img) = &mut content[0] else { unreachable!() };
            img.data.clone_from(&big);
        }
        ImageEvictions::default().apply(&mut messages, &m, &request(0));
        assert_eq!(messages.iter().filter(|m| m.image_stats().0 > 0).count(), 3);
    }

    #[test]
    fn a_gateway_keeps_the_generic_limit_and_the_providers_own_api_gets_the_official_one() {
        let mut m = ModelSpec::gateway("anthropic/claude", 1_000_000, 32_000);
        assert_eq!(limits(&m, false), Limits { count: 90, bytes: None, body: None });
        m.native = true;
        assert_eq!(limits(&m, false).count, 600);
        assert_eq!(limits(&m, true), Limits { count: 90, bytes: None, body: None });
        m.context_window = 200_000;
        assert_eq!(limits(&m, false).count, 100);
        assert_eq!(limits(&model("local/llava"), false).count, 5);
    }
}
