use super::types::ProviderError;
use crate::auth::chatgpt;
use mu_base::events::wait_text;
use std::time::{Duration, SystemTime};

const OVERFLOW: [&str; 7] = [
    "prompt is too long",
    "context_length_exceeded",
    "maximum context",
    "context length",
    "exceeds the context window",
    "input is too long",
    "too many tokens",
];

/// Statuses worth retrying: timeouts, conflicts, rate limits and server faults.
pub(crate) fn retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// Whether `text` says the request overflowed the context window.
pub fn overflows(text: &str) -> bool {
    let lower = text.to_lowercase();
    OVERFLOW.iter().any(|p| lower.contains(p))
}

/// An in-band error that stands in for a cut upstream stream, as relays word it. `kind` is the
/// error's code or type.
pub(crate) fn stream_drop(kind: &str, msg: &str) -> bool {
    const DROPS: [&str; 3] =
        ["upstream_http2_stream_error", "upstream http/2 stream failed", "upstream_stream_truncated"];
    let text = format!("{kind} {msg}").to_lowercase();
    DROPS.iter().any(|p| text.contains(p))
}

/// Preserves the relay's stream-drop code if the client cannot classify the message text alone.
pub(crate) fn name_drop(kind: &str, msg: &str) -> String {
    if stream_drop(kind, msg) && !stream_drop("", msg) { format!("{kind}: {msg}") } else { msg.into() }
}

/// Anthropic's spent prepaid balance, which it answers with a 400: a usage limit of the account.
pub(crate) fn spent_credit(status: u16, body: &str) -> bool {
    status == 400 && body.to_lowercase().contains("credit balance is too low")
}

/// OpenAI's usage-policy refusal of the prompt is refused again on every replay, whatever status a
/// relay gives it.
pub(crate) fn refusal_is_final(e: ProviderError) -> ProviderError {
    const REFUSAL: &str = "your prompt was flagged as potentially violating our usage policy";
    match e {
        ProviderError::Retryable { msg, .. } | ProviderError::RateLimit { msg, .. }
            if msg.to_lowercase().contains(REFUSAL) =>
        {
            ProviderError::Fatal(msg)
        }
        e => e,
    }
}

/// The one place a class becomes an error. Each wire decides `retryable` and `overflow` from what
/// it sees (a status, an error code or type, the text); overflow wins.
pub(crate) fn classify(msg: String, retry_after: Option<Duration>, retryable: bool, overflow: bool) -> ProviderError {
    if overflow {
        ProviderError::Overflow(msg)
    } else if retryable {
        ProviderError::Retryable { msg, retry_after }
    } else {
        ProviderError::Fatal(msg)
    }
}

/// Delay before attempt `attempt + 1`: `retry-after` when given (already within the user's limit,
/// see `too_long`), else 2^attempt s capped at 60 s, with ±20% jitter on the computed backoff.
pub fn backoff(attempt: u32, retry_after: Option<Duration>) -> Duration {
    match retry_after {
        Some(d) => d,
        None => jitter(Duration::from_secs(1u64 << attempt.min(6)).min(Duration::from_secs(60)), unit_random()),
    }
}

/// The wait the omp gateway appends to an error's text as `retry-after-ms=N` when it relays a
/// provider error (an in-stream error event has no headers to carry it).
pub fn hint(msg: &str) -> Option<Duration> {
    const KEY: &str = "retry-after-ms=";
    let mut from = 0;
    while let Some(i) = msg[from..].find(KEY) {
        let start = from + i;
        from = start + KEY.len();
        if start > 0 && !msg[..start].ends_with(char::is_whitespace) {
            continue;
        }
        let num: String = msg[from..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if let Ok(ms) = num.parse::<f64>()
            && ms >= 0.0
            && let Ok(d) = Duration::try_from_secs_f64(ms / 1000.0)
        {
            return Some(d);
        }
    }
    None
}

/// `d` scaled by a factor in 0.8..=1.2; `r` is in 0.0..1.0.
pub fn jitter(d: Duration, r: f64) -> Duration {
    d.mul_f64(0.8 + 0.4 * r.clamp(0.0, 1.0))
}

fn unit_random() -> f64 {
    let b = uuid::Uuid::new_v4().as_u128() as u64;
    (b >> 11) as f64 / (1u64 << 53) as f64
}

/// `Retry-After` beyond `limit`: not worth waiting for. Returns the fatal error to show.
pub fn too_long(retry_after: Option<Duration>, limit: Duration) -> Option<ProviderError> {
    let d = retry_after.filter(|d| *d > limit)?;
    Some(ProviderError::Fatal(format!(
        "rate limited; retry after {} (waits up to {} are retried; see [retry] in config.toml)",
        wait_text(d),
        wait_text(limit)
    )))
}

/// Percent of the model's context window a request is estimated to fill.
pub fn context_fill(req: &super::types::Request<'_>) -> f64 {
    let window = u64::from(req.model.context_window);
    if window == 0 {
        return 100.0;
    }
    let tokens = req.system.len() as u64 / 4
        + mu_base::tool::tool_tokens(req.tools)
        + req.messages.iter().map(|m| m.estimate_tokens(req.model)).sum::<u64>();
    tokens as f64 * 100.0 / window as f64
}

const LOGIN_HINT: &str = "\nIf the gateway needs a login, log in to it first.";

/// What a ChatGPT plan error code tells the user, as `(retryable, text)`; `None` for codes the plan
/// does not use. `param` is the field the API refused (`error.param`).
pub(crate) fn chatgpt_text(code: &str, msg: &str, param: &str) -> Option<(bool, String)> {
    let usage = chatgpt::USAGE_URL;
    Some(match code {
        "subscription_sharing_user_not_eligible" => {
            (false, format!("this ChatGPT account is not eligible to use its plan here: {msg}"))
        }
        "subscription_sharing_usage_limit_exceeded" => {
            (false, format!("your ChatGPT plan usage limit is reached; open Manage usage at {usage}"))
        }
        "subscription_sharing_workplace_individual_usage_limit_exceeded" => (
            false,
            "your individual ChatGPT usage limit in this workspace is reached; ask the workspace admin to raise it"
                .into(),
        ),
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => {
            (true, format!("ChatGPT plan usage is temporarily unavailable: {msg}"))
        }
        "subscription_sharing_unsupported_capability" => {
            let what = if param.is_empty() { "this request" } else { param };
            (false, format!("the ChatGPT plan does not support {what}: {msg}"))
        }
        "subscription_sharing_route_not_supported" => {
            (false, format!("the ChatGPT plan does not accept this request: {msg}"))
        }
        "subscription_sharing_invalid_user"
        | "chatpass_v2_scope_not_authorized"
        | "chatpass_v2_invalid_authorization_context" => {
            (false, "the ChatGPT sign-in is not accepted for this request; run /login to sign in again".into())
        }
        _ => return None,
    })
}

/// The error for a non-2xx answer over the ChatGPT plan. The plan's `error.code` (or a bare `detail`)
/// decides the class, else the status. The HTTP status, body and request id stay in the text.
pub fn chatgpt_error(
    status: u16,
    retry_after: Option<Duration>,
    body: &str,
    request_id: Option<&str>,
) -> ProviderError {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = v["error"]["code"].as_str().unwrap_or("");
    let msg = v["error"]["message"].as_str().or(v["detail"].as_str()).unwrap_or("");
    let param = v["error"]["param"].as_str().unwrap_or("");
    let id = request_id.map(|id| format!("\nrequest id: {id}")).unwrap_or_default();
    let shown: String = body.chars().take(2000).collect();
    let named = if code.is_empty() { String::new() } else { format!(" ({code})") };
    let detail = format!("\nHTTP {status}{named}: {shown}{id}");
    match chatgpt_text(code, msg, param) {
        Some((retryable, t)) => classify(t + &detail, retry_after, retryable, false),
        None => match status {
            503 => {
                ProviderError::Retryable { msg: format!("ChatGPT plan routing is unavailable{detail}"), retry_after }
            }
            401 => ProviderError::Fatal(format!(
                "the ChatGPT sign-in was not accepted; run /login to sign in again{detail}"
            )),
            403 => ProviderError::Fatal(format!("ChatGPT plan usage is not allowed here (policy or region){detail}")),
            _ => append(classify_http(status, retry_after, body, Some(chatgpt::LABEL)), &id),
        },
    }
}

/// `tail` after an error's text.
pub(crate) fn append(e: ProviderError, tail: &str) -> ProviderError {
    match e {
        ProviderError::Retryable { msg, retry_after } => ProviderError::Retryable { msg: msg + tail, retry_after },
        ProviderError::RateLimit { msg, retry_after } => ProviderError::RateLimit { msg: msg + tail, retry_after },
        ProviderError::Overflow(m) => ProviderError::Overflow(m + tail),
        ProviderError::Fatal(m) => ProviderError::Fatal(m + tail),
        ProviderError::Dropped(m) => ProviderError::Dropped(m + tail),
        ProviderError::Aborted | ProviderError::ReasoningRefusal => e,
    }
}

/// `retry-after-ms` (else `retry-after`, in seconds or as an HTTP date) and `x-should-retry`.
pub fn headers(h: &reqwest::header::HeaderMap) -> (Option<Duration>, Option<bool>) {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(str::trim);
    let after = get("retry-after-ms")
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis)
        .or_else(|| get("retry-after").and_then(retry_after_value));
    let should = match get("x-should-retry") {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    };
    (after, should)
}

/// A `Retry-After` value: delay seconds, or an HTTP date measured from now (already past: no wait).
fn retry_after_value(v: &str) -> Option<Duration> {
    if let Ok(secs) = v.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = httpdate::parse_http_date(v).ok()?;
    Some(at.duration_since(SystemTime::now()).unwrap_or(Duration::ZERO))
}

/// A provider that says not to retry is believed. Only native routes honour it: the gateway's
/// behaviour stays as it was.
pub fn honour_should_retry(e: ProviderError, should_retry: Option<bool>) -> ProviderError {
    match (e, should_retry) {
        (ProviderError::Retryable { msg, .. } | ProviderError::RateLimit { msg, .. }, Some(false)) => {
            ProviderError::Fatal(msg)
        }
        (e, _) => e,
    }
}

/// The error for a non-2xx response. `native` is the provider's label when the request went to its
/// own API (see `classify_http`).
pub fn http_error(
    status: u16,
    retry_after: Option<Duration>,
    should_retry: Option<bool>,
    body: &str,
    native: Option<&str>,
) -> ProviderError {
    let e = classify_http(status, retry_after, body, native);
    if native.is_some() { honour_should_retry(e, should_retry) } else { e }
}

/// `native` is the provider's label when the request went to its own API: a rejected key then
/// says so, instead of pointing at omp's login.
pub fn classify_http(status: u16, retry_after: Option<Duration>, body: &str, native: Option<&str>) -> ProviderError {
    let mut msg = format!("HTTP {status}: {}", body.chars().take(2000).collect::<String>());
    match native {
        None => {
            if matches!(status, 401 | 403) || (status == 404 && body.to_lowercase().contains("unknown model")) {
                msg.push_str(LOGIN_HINT);
            }
        }
        Some(label) if matches!(status, 401 | 403) && label == chatgpt::LABEL => {
            msg.push_str("\nThe ChatGPT sign-in was not accepted; run /login to sign in again");
        }
        Some(label) if matches!(status, 401 | 403) => {
            msg.push_str(&format!("\n{label} rejected the API key; run /login to replace it"));
        }
        Some(_) => {}
    }
    if status == 429 {
        ProviderError::RateLimit { msg, retry_after }
    } else {
        classify(msg, retry_after, retryable_status(status), matches!(status, 400 | 413) && overflows(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflowing_hint_does_not_panic() {
        let msg = format!("retry-after-ms={}", "9".repeat(40));
        assert_eq!(hint(&msg), None);
    }

    #[test]
    fn backoff_schedule() {
        for (a, base) in [(1, 2.0), (2, 4.0), (3, 8.0), (4, 16.0), (9, 60.0)] {
            let d = backoff(a, None).as_secs_f64();
            assert!(d >= base * 0.8 - 1e-9 && d <= base * 1.2 + 1e-9, "{a}: {d}");
        }
        assert_eq!(jitter(Duration::from_secs(10), 0.0), Duration::from_secs(8));
        assert_eq!(jitter(Duration::from_secs(10), 1.0), Duration::from_secs(12));
        assert_eq!(backoff(1, Some(Duration::from_secs(7))).as_secs(), 7);
        assert_eq!(hint(r#"429 {"type":"error"} retry-after-ms=301000"#), Some(Duration::from_secs(301)));
        assert_eq!(hint("retry-after-ms=1500.5 x"), Some(Duration::from_micros(1_500_500)));
        assert_eq!(hint("x-retry-after-ms=5"), None);
        assert_eq!(hint("HTTP 429: slow down"), None);
        let limit = Duration::from_secs(120);
        let e = too_long(Some(Duration::from_secs(900)), limit).unwrap().to_string();
        assert!(e.contains("retry after 15m") && e.contains("up to 2m"), "{e}");
        assert!(too_long(Some(limit), limit).is_none());
        assert!(too_long(Some(Duration::from_secs(7200)), Duration::MAX).is_none());
    }

    fn gw(status: u16, body: &str) -> ProviderError {
        classify_http(status, None, body, None)
    }

    #[test]
    fn native_rate_limit_honours_do_not_retry_but_gateway_keeps_identity() {
        assert!(matches!(http_error(429, None, Some(false), "limited", Some("Anthropic")), ProviderError::Fatal(_)));
        assert!(matches!(http_error(429, None, Some(false), "limited", None), ProviderError::RateLimit { .. }));
        assert!(matches!(
            http_error(429, None, Some(true), "limited", Some("Anthropic")),
            ProviderError::RateLimit { .. }
        ));
    }

    #[test]
    fn classification() {
        assert!(matches!(gw(529, "x"), ProviderError::Retryable { .. }));
        assert!(matches!(gw(400, "Prompt is too long: 300000 tokens"), ProviderError::Overflow(_)));
        assert!(matches!(gw(400, "bad field"), ProviderError::Fatal(_)));
        assert!(matches!(gw(401, "no"), ProviderError::Fatal(_)));
        let e = gw(404, r#"{"message":"Unknown model: x/y"}"#).to_string();
        assert!(e.contains("log in to it first"), "{e}");
        assert!(!gw(400, "bad field").to_string().contains("log in to it first"));
    }

    #[test]
    fn chatgpt_codes_map_to_the_documented_classes() {
        let usage = chatgpt_error(
            429,
            None,
            r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit"}}"#,
            Some("req_1"),
        );
        let s = usage.to_string();
        assert!(matches!(usage, ProviderError::Fatal(_)), "{s}");
        assert!(s.contains("https://chatgpt.com/settings/usage") && s.contains("req_1"), "{s}");
        let busy = chatgpt_error(503, None, r#"{"error":{"code":"subscription_sharing_usage_unavailable"}}"#, None);
        assert!(matches!(busy, ProviderError::Retryable { .. }));
        let routing = chatgpt_error(503, None, r#"{"detail":"Direct routing unavailable"}"#, None);
        assert!(matches!(routing, ProviderError::Retryable { .. }));
        let cap = chatgpt_error(
            400,
            None,
            r#"{"error":{"code":"subscription_sharing_unsupported_capability","param":"tools[0].type"}}"#,
            None,
        )
        .to_string();
        assert!(cap.contains("tools[0].type"), "{cap}");
        assert!(matches!(chatgpt_error(403, None, r#"{"detail":"region"}"#, None), ProviderError::Fatal(_)));
        let e = chatgpt_error(401, None, r#"{"detail":"no"}"#, None).to_string();
        assert!(e.contains("/login") && !e.contains("API key"), "{e}");
        assert!(matches!(chatgpt_error(400, None, r#"{"error":{"message":"bad"}}"#, None), ProviderError::Fatal(_)));
        let v = classify_http(401, None, "x", Some(chatgpt::LABEL)).to_string();
        assert!(v.contains("sign-in was not accepted") && !v.contains("gateway"), "{v}");
    }

    #[test]
    fn a_usage_policy_refusal_is_final_whatever_the_status() {
        let body = r#"{"error":{"message":"Your prompt was flagged as potentially violating our usage policy."}}"#;
        for status in [429, 500, 502, 503] {
            let e = refusal_is_final(gw(status, body));
            assert!(matches!(e, ProviderError::Fatal(_)), "{status}: {e:?}");
        }
        assert!(matches!(refusal_is_final(gw(503, "busy")), ProviderError::Retryable { .. }));
    }

    #[test]
    fn relayed_stream_drops_are_recognised() {
        assert!(stream_drop("upstream_http2_stream_error", ""));
        assert!(stream_drop("api_error", "Upstream HTTP/2 stream failed"));
        assert!(stream_drop("upstream_stream_truncated", "cut"));
        assert!(!stream_drop("invalid_request_error", "bad field"));
    }

    #[test]
    fn only_a_400_about_the_credit_balance_is_spent_credit() {
        let body = r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#;
        assert!(spent_credit(400, body));
        assert!(!spent_credit(500, body));
        assert!(!spent_credit(400, "bad field"));
    }

    #[test]
    fn the_login_hint_depends_on_the_route() {
        let e = classify_http(401, None, "invalid x-api-key", Some("Anthropic")).to_string();
        assert!(e.contains("Anthropic rejected the API key; run /login to replace it"), "{e}");
        assert!(!e.contains("gateway"), "{e}");
        let e = classify_http(403, None, "", Some("Baseten")).to_string();
        assert!(e.contains("Baseten rejected the API key"), "{e}");
        assert!(gw(401, "no").to_string().contains("If the gateway needs a login"));
        // a native 404 is a missing model, not a login problem
        assert!(
            !classify_http(404, None, r#"{"message":"Unknown model"}"#, Some("OpenAI")).to_string().contains("/login")
        );
    }

    fn map(pairs: &[(&str, &str)]) -> reqwest::header::HeaderMap {
        let mut m = reqwest::header::HeaderMap::new();
        for (k, v) in pairs {
            m.insert(reqwest::header::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        m
    }

    #[test]
    fn a_date_retry_after_is_the_wait_from_now() {
        let at = SystemTime::now() + Duration::from_secs(30);
        let future = httpdate::fmt_http_date(at);
        let (d, _) = headers(&map(&[("retry-after", future.as_str())]));
        let d = d.expect("a date parses");
        assert!((25..=31).contains(&d.as_secs()), "{d:?}");
        let past = httpdate::fmt_http_date(SystemTime::now() - Duration::from_secs(60));
        assert_eq!(headers(&map(&[("retry-after", past.as_str())])).0, Some(Duration::ZERO));
    }

    #[test]
    fn retry_headers() {
        let (d, s) = headers(&map(&[("retry-after", "7")]));
        assert_eq!((d, s), (Some(Duration::from_secs(7)), None));
        // retry-after-ms is more precise and wins
        let (d, _) = headers(&map(&[("retry-after", "7"), ("retry-after-ms", "1500")]));
        assert_eq!(d, Some(Duration::from_millis(1500)));
        let (d, s) = headers(&map(&[("x-should-retry", "false")]));
        assert_eq!((d, s), (None, Some(false)));
        assert_eq!(headers(&map(&[("x-should-retry", "true")])).1, Some(true));
        assert_eq!(headers(&map(&[("retry-after", "soon")])).0, None);
    }

    #[test]
    fn only_the_native_route_honours_x_should_retry() {
        let gateway = http_error(529, None, Some(false), "busy", None);
        assert!(matches!(gateway, ProviderError::Retryable { .. }), "{gateway:?}");
        let native = http_error(529, None, Some(false), "busy", Some("Anthropic"));
        assert!(matches!(native, ProviderError::Fatal(_)), "{native:?}");
        assert!(matches!(http_error(529, None, None, "busy", Some("Anthropic")), ProviderError::Retryable { .. }));
    }
}
