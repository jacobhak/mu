//! Subscription usage windows (`5h`, `7d`) from the gateway's `GET /v1/usage`.
//!
//! Only an already-running gateway is queried: the lookup asks the gateway plugin to peek
//! (`provider/endpoint` with `start: false`), so refreshing never starts one.
//! The gateway caches each account's usage for 5 minutes and fetches it upstream on a miss, so a call can
//! take seconds; callers run it off the agent loop.
use crate::provider::endpoint::PeekFn;
use mu_base::events::{ProviderUsage, QuotaWindow};
use serde_json::Value;
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const TIMEOUT: Duration = Duration::from_secs(15);

/// The windows reported for `provider`. Tiered (per-model) limits are skipped.
pub fn parse_usage(body: &str, provider: &str, now_ms: i64) -> Option<ProviderUsage> {
    let v: Value = serde_json::from_str(body).ok()?;
    let report = v["reports"].as_array()?.iter().find(|r| r["provider"].as_str() == Some(provider))?;
    let mut windows: Vec<QuotaWindow> = Vec::new();
    for limit in report["limits"].as_array()? {
        if !limit["scope"]["tier"].is_null() {
            continue;
        }
        // One malformed limit must not hide the others.
        let Some(id) = limit["window"]["id"].as_str() else { continue };
        let label = match id {
            "5h" => "5h",
            "1d" => "1d",
            "7d" => "7d",
            _ => continue,
        };
        if windows.iter().any(|w| w.label == label) {
            continue;
        }
        let amount = &limit["amount"];
        let used_percent = match (amount["usedFraction"].as_f64(), amount["used"].as_f64(), amount["limit"].as_f64()) {
            (Some(f), _, _) => f * 100.0,
            (None, Some(u), Some(l)) if l > 0.0 => u / l * 100.0,
            _ => continue,
        };
        let resets_at = limit["window"]["resetsAt"].as_i64().unwrap_or(now_ms);
        let resets_in = Duration::from_millis((resets_at - now_ms).max(0) as u64);
        windows.push(QuotaWindow { label: label.into(), used_percent, resets_in });
    }
    (!windows.is_empty()).then(|| ProviderUsage { provider: provider.into(), windows })
}

/// Reads the usage of a key (`antigravity/gemini`) from a local program instead of the gateway. `None`: the
/// read failed. A successful local read with no windows means the account has no subscription limits.
pub type LocalFn = Rc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Option<ProviderUsage>>>>>;

pub enum Fetch {
    Got(ProviderUsage),
    /// No gateway is running; checking again is a plugin call.
    NoGateway,
    /// The request failed, timed out, or the report has no windows for the provider.
    Failed,
}

pub async fn fetch(peek: Option<PeekFn>, provider: &str) -> Fetch {
    let Some(peek) = peek else { return Fetch::NoGateway };
    let Some((url, token)) = peek().await else { return Fetch::NoGateway };
    let body = async {
        crate::net::install_crypto();
        let client = reqwest::Client::builder().timeout(TIMEOUT).build().ok()?;
        client
            .get(format!("{url}/v1/usage"))
            .bearer_auth(token)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .text()
            .await
            .ok()
    };
    let body = body.await;
    let now_ms = jiff::Timestamp::now().as_millisecond();
    match body.and_then(|b| parse_usage(&b, provider, now_ms)) {
        Some(u) => Fetch::Got(u),
        None => Fetch::Failed,
    }
}

/// How often a local program is asked: it spawns a process and queries the account upstream.
const LOCAL_INTERVAL: Duration = Duration::from_secs(300);

/// Quota refresh cadence: a minute after success; 5s, 10s, 20s, 40s, then a minute after failures.
fn interval(failures: u32) -> Duration {
    match failures {
        0 => Duration::from_secs(60),
        n => Duration::from_secs(5u64 << (n - 1).min(4)).min(Duration::from_secs(60)),
    }
}

/// While no gateway runs, check again this often (a plugin call), so quota shows soon after the
/// first request starts one.
const NO_GATEWAY_INTERVAL: Duration = Duration::from_secs(5);

type Slot = Rc<RefCell<Option<(String, Fetch)>>>;

/// Keeps the provider's usage windows fresh in the background and answers what the status line needs.
/// It never waits on the network: a fetch runs as a task, and its result is picked up by `tick`.
pub struct QuotaTracker {
    usage: Option<ProviderUsage>,
    /// The provider the session uses now, for the driver that ticks without the agent.
    provider: String,
    /// When the last fetch finished; `None` means one is due now.
    at: Option<Instant>,
    failures: u32,
    /// The last fetch found no running gateway (cheap to re-check, so retried on a short fixed interval).
    no_gateway: bool,
    inflight: bool,
    /// A manual refresh requested while a fetch was in flight.
    refresh_pending: bool,
    /// Native models are metered by API key: nothing to fetch, and nothing to wake for.
    paused: bool,
    /// Quota is fetched only for the top-level interactive agent.
    pub enabled: bool,
    /// Looks up a running gateway; without one there is nothing to fetch.
    peek: Option<PeekFn>,
    /// Keys starting with a registered prefix are read by its function, not from the gateway.
    locals: Vec<(String, LocalFn)>,
    /// The background fetch writes its result here and pings `wake`.
    slot: Slot,
    wake: UnboundedSender<()>,
    wake_rx: Option<UnboundedReceiver<()>>,
}

impl Default for QuotaTracker {
    fn default() -> Self {
        let (wake, wake_rx) = unbounded_channel();
        Self {
            usage: None,
            provider: String::new(),
            at: None,
            failures: 0,
            no_gateway: false,
            inflight: false,
            refresh_pending: false,
            paused: false,
            enabled: false,
            peek: None,
            locals: Vec::new(),
            slot: Rc::new(RefCell::new(None)),
            wake,
            wake_rx: Some(wake_rx),
        }
    }
}

impl QuotaTracker {
    pub fn set_peek(&mut self, p: PeekFn) {
        self.peek = Some(p);
    }

    /// Reads the keys that start with the source's prefix through its function instead of the gateway.
    pub fn set_local(&mut self, source: Option<(String, LocalFn)>) {
        self.locals.clear();
        if let Some(s) = source {
            self.locals.push(s);
        }
    }

    /// Registers a local quota source for keys starting with `prefix` (replacing any prior source for `prefix`).
    pub fn add_local(&mut self, prefix: String, f: LocalFn) {
        self.locals.retain(|(p, _)| p != &prefix);
        self.locals.push((prefix, f));
    }

    fn local_for(&self, key: &str) -> Option<LocalFn> {
        self.locals.iter().find(|(prefix, _)| key.starts_with(prefix.as_str())).map(|(_, f)| f.clone())
    }

    /// The receiver that is pinged when a fetch finishes; taken once by the run loop.
    pub fn take_wake(&mut self) -> Option<UnboundedReceiver<()>> {
        self.wake_rx.take()
    }

    pub fn set_provider(&mut self, provider: &str) {
        if self.provider != provider {
            self.provider = provider.to_string();
        }
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// The windows for `provider`, if the last fetch was for it.
    pub fn usage_for(&self, provider: &str) -> Option<ProviderUsage> {
        self.usage.as_ref().filter(|q| q.provider == provider && !q.windows.is_empty()).cloned()
    }

    /// Whether `provider` bills a subscription. Every request goes through the gateway, which reports
    /// usage windows only for subscription (OAuth) accounts; a provider that keeps answering without
    /// any is metered by API key. Assumed subscription until that is known.
    pub fn is_subscription(&self, provider: &str) -> bool {
        match self.usage.as_ref().filter(|q| q.provider == provider) {
            Some(q) => !q.windows.is_empty() || self.local_for(provider).is_none(),
            None => self.failures < 3,
        }
    }

    /// The provider changed: what was learned about the old one no longer applies.
    pub fn provider_changed(&mut self) {
        self.at = None;
        self.failures = 0;
        let _ = self.wake.send(());
    }

    /// Pausing (a native model) stops fetching and makes `wait` long, so the run loop idles. Resuming
    /// fetches at once.
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        if !paused {
            self.at = None;
            // The driver may be asleep for the paused hour.
            let _ = self.wake.send(());
        }
    }

    /// Fetch now, or once more after the current fetch completes, regardless of the normal cadence.
    pub fn force_refresh(&mut self, provider: &str) {
        if !self.enabled || self.paused {
            return;
        }
        if self.inflight {
            self.refresh_pending = true;
        } else {
            self.at = None;
            self.tick(provider);
        }
    }

    /// Time until the next fetch is due. Long while one is in flight: its completion wakes the run loop.
    pub fn wait(&self) -> Duration {
        if !self.enabled || self.paused || self.inflight {
            return Duration::from_secs(3600);
        }
        let Some(at) = self.at else { return Duration::ZERO };
        let every = if self.no_gateway {
            NO_GATEWAY_INTERVAL
        } else if self.failures == 0 && self.local_for(&self.provider).is_some() {
            LOCAL_INTERVAL
        } else {
            interval(self.failures)
        };
        every.saturating_sub(at.elapsed())
    }

    /// Applies a finished fetch, then starts the next one if due.
    pub fn tick(&mut self, provider: &str) {
        if !self.enabled || self.paused {
            return;
        }
        if let Some((fetched_for, got)) = self.slot.borrow_mut().take() {
            self.inflight = false;
            self.at = Some(Instant::now());
            match got {
                Fetch::Got(q) => {
                    self.failures = 0;
                    self.no_gateway = false;
                    self.usage = Some(q);
                }
                Fetch::NoGateway => self.no_gateway = true,
                Fetch::Failed => {
                    self.no_gateway = false;
                    self.failures = self.failures.saturating_add(1);
                }
            }
            // Fetched for a provider the session has since switched away from: fetch again now.
            if fetched_for != provider || self.refresh_pending {
                self.at = None;
            }
            self.refresh_pending = false;
        }
        if self.inflight || !self.wait().is_zero() {
            return;
        }
        self.inflight = true;
        let (provider, slot, wake, peek, local) =
            (provider.to_string(), self.slot.clone(), self.wake.clone(), self.peek.clone(), self.local_for(provider));
        tokio::task::spawn_local(async move {
            let got = match local {
                Some(read) => read(provider.clone()).await.map_or(Fetch::Failed, Fetch::Got),
                None => fetch(peek, &provider).await,
            };
            *slot.borrow_mut() = Some((provider, got));
            let _ = wake.send(());
        });
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_usage(&mut self, usage: ProviderUsage) {
        self.usage = Some(usage);
    }

    /// Delivers a pushed or completed quota update into the slot and wakes the status driver.
    pub fn deliver(&mut self, usage: ProviderUsage) {
        self.inflight = true;
        *self.slot.borrow_mut() = Some((usage.provider.clone(), Fetch::Got(usage)));
        let _ = self.wake.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_without_a_window_id_is_skipped() {
        let body = r#"{"reports":[{"provider":"anthropic","limits":[
            {"scope":{},"window":{},"amount":{"usedFraction":0.5}},
            {"scope":{},"window":{"id":"5h","resetsAt":0},"amount":{"usedFraction":0.5}}]}]}"#;
        assert_eq!(parse_usage(body, "anthropic", 0).unwrap().windows.len(), 1);
    }

    #[test]
    fn parses_windows_for_one_provider() {
        let body = r#"{"generatedAt":0,"reports":[
          {"provider":"openai-codex","limits":[]},
          {"provider":"anthropic","limits":[
            {"scope":{"provider":"anthropic","windowId":"5h","shared":true},"window":{"id":"5h","resetsAt":8200000},
             "amount":{"used":87,"limit":100,"usedFraction":0.87,"unit":"percent"}},
            {"scope":{"provider":"anthropic","windowId":"7d","tier":"fable"},"window":{"id":"7d","resetsAt":0},
             "amount":{"used":99,"limit":100,"usedFraction":0.99,"unit":"percent"}},
            {"scope":{"provider":"anthropic","windowId":"7d","shared":true},"window":{"id":"7d","resetsAt":346600000},
             "amount":{"used":17,"limit":100,"usedFraction":0.17,"unit":"percent"}}
          ]}]}"#;
        let u = parse_usage(body, "anthropic", 1_000_000).unwrap();
        assert_eq!(u.windows.len(), 2);
        assert_eq!(u.windows[0].label, "5h");
        assert!((u.windows[0].used_percent - 87.0).abs() < 1e-9);
        assert_eq!(u.windows[0].resets_in, Duration::from_secs(7200));
        assert_eq!(u.windows[1].label, "7d");
        assert!((u.windows[1].used_percent - 17.0).abs() < 1e-9);
        assert!(parse_usage(body, "google", 0).is_none());
    }

    #[test]
    fn retries_fast_then_settles() {
        let s: Vec<u64> = (0..7).map(|n| interval(n).as_secs()).collect();
        assert_eq!(s, [60, 5, 10, 20, 40, 60, 60]);
        assert_eq!(interval(u32::MAX).as_secs(), 60);
    }

    #[test]
    fn subscription_until_the_provider_keeps_answering_without_windows() {
        let mut q = QuotaTracker::default();
        assert!(q.is_subscription("anthropic"));
        q.failures = 3;
        assert!(!q.is_subscription("anthropic"));
        q.usage = Some(ProviderUsage { provider: "anthropic".into(), windows: vec![] });
        assert!(q.is_subscription("anthropic"), "windows reported: a subscription");
        assert!(!q.is_subscription("openai"));
        q.provider_changed();
        assert!(q.is_subscription("openai"));
        assert_eq!(q.wait(), Duration::from_secs(3600), "disabled: nothing to wait for");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn force_refresh_bypasses_cadence() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut q = QuotaTracker { enabled: true, at: Some(Instant::now()), ..Default::default() };
                assert!(!q.wait().is_zero());
                q.force_refresh("anthropic");
                assert!(q.inflight);
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn force_refresh_during_fetch_starts_another_after_completion() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut q = QuotaTracker { enabled: true, inflight: true, ..Default::default() };
                q.force_refresh("anthropic");
                assert!(q.refresh_pending);
                *q.slot.borrow_mut() = Some(("anthropic".into(), Fetch::Failed));
                q.tick("anthropic");
                assert!(q.inflight);
                assert!(!q.refresh_pending);
                assert_eq!(q.failures, 1);
            })
            .await;
    }

    #[test]
    fn force_refresh_respects_disabled_and_paused() {
        let mut q = QuotaTracker { at: Some(Instant::now()), ..Default::default() };
        q.force_refresh("anthropic");
        assert!(!q.inflight);
        assert!(q.at.is_some());
        q.enabled = true;
        q.set_paused(true);
        q.force_refresh("anthropic");
        assert!(!q.inflight);
        assert!(q.at.is_some());
        q.inflight = true;
        q.force_refresh("anthropic");
        assert!(!q.refresh_pending);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn no_running_gateway_is_reported_as_none() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut q = QuotaTracker { enabled: true, ..Default::default() };
                q.set_peek(Rc::new(|| Box::pin(async { None })));
                let mut wake = q.take_wake().unwrap();
                q.tick("anthropic");
                assert!(q.inflight);
                wake.recv().await.unwrap();
                q.tick("anthropic");
                assert!(q.no_gateway && q.failures == 0, "no gateway is not a failed fetch");
            })
            .await;
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_local_key_is_read_by_its_program_and_not_the_gateway() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut q = QuotaTracker { enabled: true, ..Default::default() };
                q.set_local(Some((
                    "antigravity/".into(),
                    Rc::new(|key: String| {
                        Box::pin(async move {
                            let w = QuotaWindow { label: "5h".into(), used_percent: 10.0, resets_in: Duration::ZERO };
                            Some(ProviderUsage { provider: key, windows: vec![w] })
                        })
                    }),
                )));
                let mut wake = q.take_wake().unwrap();
                q.set_provider("antigravity/gemini");
                q.tick("antigravity/gemini");
                wake.recv().await.unwrap();
                q.tick("antigravity/gemini");
                assert_eq!(q.usage_for("antigravity/gemini").unwrap().windows.len(), 1);
                assert!(q.wait() > Duration::from_secs(60), "a local read is paced slower than the gateway's");
                assert!(q.local_for("anthropic").is_none());
            })
            .await;
    }

    #[test]
    fn a_paused_tracker_sleeps_and_fetches_nothing() {
        let mut q = QuotaTracker { enabled: true, ..Default::default() };
        assert_eq!(q.wait(), Duration::ZERO, "unpaused and due: fetch now");
        q.set_paused(true);
        assert!(q.wait() >= Duration::from_secs(3600), "paused: the run loop must not spin");
        q.tick("anthropic");
        assert!(!q.inflight, "paused: no fetch is started, so no task is spawned");
        q.set_paused(false);
        assert_eq!(q.wait(), Duration::ZERO, "resuming fetches at once");
    }
}
