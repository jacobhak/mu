//! Model request milestones drive live stall status, reply notes and `/debug request`.

use crate::events::{AgentEvent, wait_text};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// No progress for this long shows the request's phase.
pub const STALL_AFTER: Duration = Duration::from_secs(20);
/// A first token or a silence at least this long is noted on the reply.
pub const NOTE_AFTER: Duration = Duration::from_secs(60);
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
    first_token: Option<Duration>,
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
            first_token: None,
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
            self.first_token.get_or_insert(now.saturating_duration_since(self.started));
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

    /// Since when nothing of the reply has arrived.
    fn quiet_since(&self) -> Instant {
        self.last_data.unwrap_or(self.attempt)
    }

    /// Where a live attempt stands.
    fn phase(&self, now: Instant, stall_after: Duration) -> String {
        let since = |t: Instant| wait_text(now.saturating_duration_since(t));
        if now < self.attempt {
            return format!("retrying in {}", wait_text(self.attempt - now));
        }
        let attempt = if self.retries > 0 { format!("attempt {} · ", self.retries + 1) } else { String::new() };
        match (self.last_data, self.headers) {
            (Some(last), _) if now.saturating_duration_since(last) >= stall_after => format!("no data {}", since(last)),
            (Some(_), _) => "receiving".into(),
            (None, Some((at, status))) => format!("{attempt}{status} · waiting for the first event {}", since(at)),
            (None, None) => format!("{attempt}waiting for a response {}", since(self.attempt)),
        }
    }

    /// The line to show while the request is live: once it has made no progress for
    /// [`STALL_AFTER`], or at once when `follow`ed. A retry wait has its own countdown.
    pub fn line(&self, now: Instant, follow: bool) -> Option<String> {
        self.line_with_stall_after(now, follow, STALL_AFTER)
    }

    /// Like [`Self::line`], with an explicit silence threshold.
    pub fn line_with_stall_after(&self, now: Instant, follow: bool, stall_after: Duration) -> Option<String> {
        if self.ended.is_some() || (!follow && now.saturating_duration_since(self.quiet_since()) < stall_after) {
            return None;
        }
        Some(format!("{} · {}", self.model, self.phase(now, stall_after)))
    }

    /// What a finished reply keeps: retries, a slow first token and a long silence.
    pub fn note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.retries > 0 {
            let noun = if self.retries == 1 { "retry" } else { "retries" };
            parts.push(format!("{} {noun} ({})", self.retries, self.last_retry));
        }
        if let Some(t) = self.first_token.filter(|t| *t >= NOTE_AFTER) {
            parts.push(format!("first token after {}", wait_text(t)));
        }
        if self.longest_silence >= NOTE_AFTER {
            parts.push(format!("stream silent {}", wait_text(self.longest_silence)));
        }
        (!parts.is_empty()).then(|| format!("Request: {}", parts.join(" · ")))
    }

    /// The latest attempt's phase and timings, plus retry totals, for `/debug request`.
    pub fn report(&self, now: Instant) -> String {
        let after = |t: Instant| wait_text(t.saturating_duration_since(self.started));
        let phase = match self.ended {
            Some(end) => format!("ended {} ago", wait_text(now.saturating_duration_since(end))),
            None => self.phase(now, STALL_AFTER),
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

/// The latest request of a session as its events report it, and whether `/debug request` follows it.
#[derive(Clone, Debug, Default)]
pub struct RequestWatch {
    pub trace: Option<RequestTrace>,
    follow: bool,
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

    /// See [`RequestTrace::line`].
    pub fn line(&self, now: Instant) -> Option<String> {
        self.trace.as_ref()?.line(now, self.follow)
    }

    /// See [`RequestTrace::line_with_stall_after`].
    pub fn line_with_stall_after(&self, now: Instant, stall_after: Duration) -> Option<String> {
        self.trace.as_ref()?.line_with_stall_after(now, self.follow, stall_after)
    }

    /// `/debug request`: turns following on or off and says where the latest request stands.
    pub fn toggle_follow(&mut self, now: Instant) -> String {
        self.follow = !self.follow;
        if !self.follow {
            return "Stopped following requests".into();
        }
        let latest = self.trace.as_ref().map_or_else(|| "No request yet".into(), |t| t.report(now));
        format!("Following requests (/debug request again to stop)\n{latest}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: Instant, s: u64) -> Instant {
        t + Duration::from_secs(s)
    }

    #[test]
    fn the_line_appears_after_20s_without_progress_and_names_the_phase() {
        let t = Instant::now();
        let mut r = RequestTrace::new("m", t);
        assert_eq!(r.line(at(t, 19), false), None);
        assert_eq!(r.line(at(t, 20), false).unwrap(), "m · waiting for a response 20s");
        r.headers(200, at(t, 25));
        assert_eq!(r.line(at(t, 30), false).unwrap(), "m · 200 · waiting for the first event 5s");
        r.data(at(t, 31));
        assert_eq!(r.line(at(t, 50), false), None, "data resets the clock");
        assert_eq!(r.line(at(t, 51), false).unwrap(), "m · no data 20s");
        r.end(at(t, 52));
        assert_eq!(r.line(at(t, 99), false), None);
    }

    #[test]
    fn a_retry_wait_is_not_a_stall_and_the_next_attempt_is_numbered() {
        let t = Instant::now();
        let mut r = RequestTrace::new("m", t);
        r.retry("429", Duration::from_secs(60), at(t, 1));
        assert_eq!(r.line(at(t, 50), false), None);
        assert_eq!(r.line(at(t, 81), false).unwrap(), "m · attempt 2 · waiting for a response 20s");
    }

    #[test]
    fn a_reply_that_stalled_or_retried_keeps_a_note() {
        let t = Instant::now();
        let mut quick = RequestTrace::new("m", t);
        quick.data(at(t, 5));
        quick.end(at(t, 30));
        assert_eq!(quick.note(), None);
        let mut slow = RequestTrace::new("m", t);
        slow.restarted(at(t, 30));
        slow.data(at(t, 95));
        slow.data(at(t, 165));
        slow.end(at(t, 170));
        assert_eq!(
            slow.note().unwrap(),
            "Request: 1 retry (restarted by you) · first token after 1m 35s · stream silent 1m 10s"
        );
    }

    #[test]
    fn following_shows_the_line_at_once_and_reports_the_last_request() {
        let t = Instant::now();
        let mut w = RequestWatch::default();
        assert!(w.toggle_follow(t).ends_with("No request yet"));
        w.on_event(&AgentEvent::Request(RequestUpdate::Sent { model: "m".into() }), t);
        assert_eq!(w.line(at(t, 1)).unwrap(), "m · waiting for a response 1s");
        w.on_event(&AgentEvent::Text("hi".into()), at(t, 2));
        assert_eq!(w.line(at(t, 3)).unwrap(), "m · receiving");
        w.on_event(&AgentEvent::Request(RequestUpdate::Ended), at(t, 4));
        assert_eq!(w.line(at(t, 90)), None);
        assert_eq!(w.toggle_follow(at(t, 5)), "Stopped following requests");
        let report = w.toggle_follow(at(t, 10));
        assert!(report.contains("m · ended 6s ago") && report.contains("first data after 2s"), "{report}");
    }
}
