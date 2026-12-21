use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::time::Instant;
use uuid::Uuid;

fn endpoint(base: &str, op: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(base)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "MU_PUSH_URL must be an HTTPS base URL"
    );
    Ok(reqwest::Url::parse(&format!("{}/v1/{op}", url.as_str().trim_end_matches('/')))?)
}

pub(crate) async fn post(op: &str, body: &Value) -> Result<Value> {
    let url = endpoint(&std::env::var("MU_PUSH_URL").context("set MU_PUSH_URL")?, op)?;
    let key = if op == "publish" { "MU_PUSH_TOKEN_FILE" } else { "MU_PUSH_ENROLL_FILE" };
    let path = std::env::var_os(key).with_context(|| format!("set {key}"))?;
    let token = zeroize::Zeroizing::new(tokio::fs::read_to_string(path).await.context("reading push credential")?);
    ensure!(!token.trim().is_empty(), "empty push credential");
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()?;
    let mut response = client.post(url).bearer_auth(token.trim()).json(body).send().await?;
    ensure!(response.status().is_success(), "push broker returned {}", response.status());
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= 8192, "oversize push response");
        bytes.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Idle,
    Busy,
    Input,
}

#[derive(Default)]
struct Session {
    id: String,
    state: State,
    // Keep the same id through retries and renewed presence, even if a response was lost.
    event: Option<Uuid>,
}

impl Session {
    fn update(&mut self, id: &str, busy: bool, waiting: bool, present: bool) {
        let next = if waiting {
            State::Input
        } else if busy {
            State::Busy
        } else {
            State::Idle
        };
        if self.id == id && self.state == next {
            return;
        }
        let finished = self.id == id && next == State::Idle && !present;
        self.event = (finished || next == State::Input).then(Uuid::new_v4);
        self.state = next;
        id.clone_into(&mut self.id);
    }

    fn pending(&mut self, present: bool) -> Option<Uuid> {
        if present && self.state == State::Idle {
            self.event = None;
        }
        self.event.filter(|_| !present)
    }
}

pub(crate) struct Push {
    timeout: Option<Duration>,
    clients: HashMap<u64, Instant>,
    session: Session,
    sending: Option<(Uuid, tokio::task::JoinHandle<()>)>,
}

impl Default for Push {
    fn default() -> Self {
        let enabled = std::env::var_os("MU_PUSH_URL").is_some() && std::env::var_os("MU_PUSH_TOKEN_FILE").is_some();
        let timeout = enabled.then(|| {
            let seconds = std::env::var("MU_PUSH_PRESENCE_SECS")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|s| (1..=86400).contains(s))
                .unwrap_or(180);
            Duration::from_secs(seconds)
        });
        Self { timeout, clients: HashMap::new(), session: Session::default(), sending: None }
    }
}

impl Drop for Push {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Push {
    pub(crate) fn enabled(&self) -> bool {
        self.timeout.is_some()
    }
    pub(crate) fn presence(&mut self, client: u64, active: bool) {
        let Some(timeout) = self.timeout else { return };
        if active {
            self.clients.insert(client, Instant::now() + timeout);
        } else {
            self.clients.remove(&client);
        }
        self.expire();
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.clients.values().copied().min()
    }

    pub(crate) fn expire(&mut self) {
        let now = Instant::now();
        self.clients.retain(|_, until| *until > now);
        self.reconcile();
    }

    pub(crate) fn update(&mut self, session: &str, busy: bool, waiting: bool) {
        if self.timeout.is_none() {
            return;
        }
        let now = Instant::now();
        self.clients.retain(|_, until| *until > now);
        self.session.update(session, busy, waiting, !self.clients.is_empty());
        self.reconcile();
    }

    fn cancel(&mut self) {
        if let Some((_, task)) = self.sending.take() {
            task.abort();
        }
    }

    fn reconcile(&mut self) {
        let pending = self.session.pending(!self.clients.is_empty());
        if pending == self.sending.as_ref().map(|(id, _)| *id) {
            return;
        }
        if let Some((id, task)) = &self.sending
            && Some(*id) == self.session.event
            && task.is_finished()
        {
            self.session.event = None;
        }
        self.cancel();
        let Some(event) = pending else { return };
        let kind = if self.session.state == State::Input { "input" } else { "idle" };
        let body = json!({"session":self.session.id,"event":event.to_string(),"kind":kind});
        let task = tokio::spawn(async move {
            let mut delay = Duration::from_secs(1);
            while post("publish", &body).await.is_err() {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(60));
            }
        });
        self.sending = Some((event, task));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publisher_requires_https_without_embedded_credentials() {
        for bad in ["http://internal", "https://user@internal", "https://internal?x", "https://internal#frag"] {
            assert!(endpoint(bad, "publish").is_err());
        }
        assert_eq!(
            endpoint("https://internal/push/", "publish").expect("valid base").as_str(),
            "https://internal/push/v1/publish"
        );
    }

    #[test]
    fn only_a_transition_to_idle_can_notify() {
        let mut s = Session::default();
        s.update("a", false, false, false);
        assert_eq!(s.pending(false), None);
        s.update("a", true, false, false);
        assert_eq!(s.pending(false), None);
        s.update("a", false, false, false);
        let first = s.pending(false).expect("settled");
        s.update("a", false, false, false);
        assert_eq!(s.pending(false), Some(first));
        assert_eq!(s.pending(true), None);
        assert_eq!(s.pending(false), None, "seeing an unsent idle alert cancels retries");
        s.update("a", true, false, false);
        assert_eq!(s.pending(false), None);
        s.update("b", false, false, false);
        assert_eq!(s.pending(false), None);
    }

    #[test]
    fn reconcile_only_unanswered_input_after_leaving() {
        let mut s = Session::default();
        s.update("a", true, true, true);
        assert_eq!(s.pending(true), None);
        let request = s.pending(false).expect("still waiting");
        s.update("a", true, true, false);
        assert_eq!(s.pending(false), Some(request));
        s.update("a", true, false, true);
        assert_eq!(s.pending(false), None);
        s.update("a", false, false, true);
        assert_eq!(s.pending(false), None, "no retrospective idle");
        s.update("a", false, true, false);
        assert_ne!(s.pending(false).expect("new request"), request);
    }

    #[test]
    fn clients_expire_independently() {
        let mut push = Push {
            timeout: Some(Duration::from_secs(180)),
            clients: HashMap::new(),
            session: Session::default(),
            sending: None,
        };
        push.presence(1, true);
        push.presence(2, true);
        push.clients.insert(1, Instant::now());
        push.expire();
        assert!(push.deadline().is_some());
        push.update("a", true, true);
        assert!(push.sending.is_none());
        push.update("a", false, false);
        push.presence(2, false);
        assert!(push.deadline().is_none());
        assert!(push.sending.is_none());
    }
}
