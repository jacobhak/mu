//! Model request milestones drive reply notes and `/debug request`.

use crate::events::{AgentEvent, wait_text};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// A silence this long is reported as `no data` rather than `receiving`.
const STALL_AFTER: Duration = Duration::from_secs(20);
/// The retry reason of a request the user aborted and resent.
const RESTARTED: &str = "restarted by you";

/// A milestone of the running model request (`AgentEvent::Request`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequestUpdate {
    Sent {
        model: String,
    },
    /// The response headers arrived.
    Headers {
        status: u16,
    },
    /// Data arrived that produced no other event.
    Progress,
    /// The user aborted the request and it was sent again: what it showed so far is discarded.
    Restarted,
    Ended,
}

#[derive(Clone, Debug)]
pub struct RequestTrace {
    model: String,
    started: Instant,
    /// The current attempt began, or will once its retry wait is over.
    attempt: Instant,
    headers: Option<(Instant, u16)>,
    first_data: Option<Instant>,
    last_data: Option<Instant>,
    longest_silence: Duration,
    retries: u32,
    last_retry: String,
    ended: Option<Instant>,
}

impl RequestTrace {
    pub fn new(model: impl Into<String>, now: Instant) -> Self {
        Self {
            model: model.into(),
            started: now,
            attempt: now,
            headers: None,
            first_data: None,
            last_data: None,
            longest_silence: Duration::ZERO,
            retries: 0,
            last_retry: String::new(),
            ended: None,
        }
    }

    pub fn live(&self) -> bool {
        self.ended.is_none()
    }

    pub fn headers(&mut self, status: u16, now: Instant) {
        self.headers = Some((now, status));
    }

    /// Reply data arrived.
    pub fn data(&mut self, now: Instant) {
        if let Some(last) = self.last_data {
            self.longest_silence = self.longest_silence.max(now.saturating_duration_since(last));
        } else {
            self.first_data = Some(now);
        }
        self.last_data = Some(now);
    }

    fn close_silence(&mut self, now: Instant) {
        if let Some(since) = self.last_data.or(self.headers.map(|h| h.0)) {
            self.longest_silence = self.longest_silence.max(now.saturating_duration_since(since));
        }
    }

    /// The attempt failed or was aborted; the next one starts after `delay`.
    pub fn retry(&mut self, reason: &str, delay: Duration, now: Instant) {
        self.close_silence(now);
        self.retries += 1;
        self.last_retry = reason.chars().take(80).collect();
        self.attempt = now + delay;
        self.headers = None;
        self.first_data = None;
        self.last_data = None;
    }

    pub fn restarted(&mut self, now: Instant) {
        self.retry(RESTARTED, Duration::ZERO, now);
    }

    pub fn end(&mut self, now: Instant) {
        if self.ended.is_none() {
            self.close_silence(now);
            self.ended = Some(now);
        }
    }

    /// Where a live attempt stands.
    fn phase(&self, now: Instant) -> String {
        let since = |t: Instant| wait_text(now.saturating_duration_since(t));
        if now < self.attempt {
            return format!("retrying in {}", wait_text(self.attempt - now));
        }
        let attempt = if self.retries > 0 { format!("attempt {} · ", self.retries + 1) } else { String::new() };
        match (self.last_data, self.headers) {
            (Some(last), _) if now.saturating_duration_since(last) >= STALL_AFTER => format!("no data {}", since(last)),
            (Some(_), _) => "receiving".into(),
            (None, Some((at, status))) => format!("{attempt}{status} · waiting for the first event {}", since(at)),
            (None, None) => format!("{attempt}waiting for a response {}", since(self.attempt)),
        }
    }

    /// What a finished reply keeps: its retries.
    pub fn note(&self) -> Option<String> {
        let noun = if self.retries == 1 { "retry" } else { "retries" };
        (self.retries > 0).then(|| format!("Request: {} {noun} ({})", self.retries, self.last_retry))
    }

    /// The latest attempt's phase and timings, plus retry totals, for `/debug request`.
    pub fn report(&self, now: Instant) -> String {
        let after = |t: Instant| wait_text(t.saturating_duration_since(self.started));
        let phase = match self.ended {
            Some(end) => format!("ended {} ago", wait_text(now.saturating_duration_since(end))),
            None => self.phase(now),
        };
        let mut out = vec![
            format!("{} · {phase}", self.model),
            format!("sent {} ago", wait_text(now.saturating_duration_since(self.started))),
        ];
        if let Some((at, status)) = self.headers {
            out.push(format!("headers {status} after {}", after(at)));
        }
        if let Some(at) = self.first_data {
            out.push(format!("first data after {}", after(at)));
        }
        out.push(format!("longest silence {}", wait_text(self.longest_silence)));
        out.push(format!("retries {}", self.retries));
        if self.retries > 0 {
            out.push(format!("last retry: {}", self.last_retry));
        }
        out.join("\n")
    }
}

/// The latest request of a session as its events report it.
#[derive(Clone, Debug, Default)]
pub struct RequestWatch {
    pub trace: Option<RequestTrace>,
}

impl RequestWatch {
    pub fn on_event(&mut self, e: &AgentEvent, now: Instant) {
        if let AgentEvent::Request(RequestUpdate::Sent { model }) = e {
            self.trace = Some(RequestTrace::new(model, now));
            return;
        }
        let Some(t) = self.trace.as_mut().filter(|t| t.live()) else { return };
        match e {
            AgentEvent::Request(RequestUpdate::Headers { status }) => t.headers(*status, now),
            AgentEvent::Request(RequestUpdate::Progress)
            | AgentEvent::Text(_)
            | AgentEvent::Thinking(_)
            | AgentEvent::ToolCallStart { .. }
            | AgentEvent::ToolCallDelta { .. } => t.data(now),
            AgentEvent::Request(RequestUpdate::Restarted) => t.restarted(now),
            AgentEvent::Retry { delay, reason, .. } => t.retry(reason, *delay, now),
            AgentEvent::Request(RequestUpdate::Ended) | AgentEvent::TurnEnd { .. } | AgentEvent::Exit => t.end(now),
            _ => {}
        }
    }

    /// `/debug request`: where the latest request stands.
    pub fn report(&self, now: Instant) -> String {
        self.trace.as_ref().map_or_else(|| "No request yet".into(), |t| t.report(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: Instant, s: u64) -> Instant {
        t + Duration::from_secs(s)
    }

    fn headline(r: &RequestTrace, now: Instant) -> String {
        r.report(now).lines().next().unwrap().to_owned()
    }

    #[test]
    fn the_report_names_the_phase() {
        let t = Instant::now();
        let mut r = RequestTrace::new("m", t);
        assert_eq!(headline(&r, at(t, 20)), "m · waiting for a response 20s");
        r.headers(200, at(t, 25));
        assert_eq!(headline(&r, at(t, 30)), "m · 200 · waiting for the first event 5s");
        r.data(at(t, 31));
        assert_eq!(headline(&r, at(t, 50)), "m · receiving");
        assert_eq!(headline(&r, at(t, 51)), "m · no data 20s");
        r.end(at(t, 52));
        assert_eq!(headline(&r, at(t, 99)), "m · ended 47s ago");
    }

    #[test]
    fn the_report_counts_down_a_retry_wait_and_numbers_the_next_attempt() {
        let t = Instant::now();
        let mut r = RequestTrace::new("m", t);
        r.retry("429", Duration::from_secs(60), at(t, 1));
        assert_eq!(headline(&r, at(t, 50)), "m · retrying in 11s");
        assert_eq!(headline(&r, at(t, 81)), "m · attempt 2 · waiting for a response 20s");
    }

    #[test]
    fn only_a_retried_reply_keeps_a_note() {
        let t = Instant::now();
        let mut slow = RequestTrace::new("m", t);
        slow.data(at(t, 95));
        slow.data(at(t, 165));
        slow.end(at(t, 170));
        assert_eq!(slow.note(), None);
        let mut retried = RequestTrace::new("m", t);
        retried.restarted(at(t, 30));
        retried.end(at(t, 40));
        assert_eq!(retried.note().unwrap(), "Request: 1 retry (restarted by you)");
    }

    #[test]
    fn the_watch_reports_the_last_request() {
        let t = Instant::now();
        let mut w = RequestWatch::default();
        assert_eq!(w.report(t), "No request yet");
        w.on_event(&AgentEvent::Request(RequestUpdate::Sent { model: "m".into() }), t);
        w.on_event(&AgentEvent::Text("hi".into()), at(t, 2));
        w.on_event(&AgentEvent::Request(RequestUpdate::Ended), at(t, 4));
        let report = w.report(at(t, 10));
        assert!(report.contains("m · ended 6s ago") && report.contains("first data after 2s"), "{report}");
    }
}
