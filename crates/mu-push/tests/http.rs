//! End-to-end through a real loopback listener, with fake APNs delivery.

use anyhow::{Result, anyhow};
use mu_push::{Broker, Deliver, Publisher, Store, Target, http};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const ENROLL: &str = "enroll-secret-enroll-secret-enroll-secret";
const PUB_LOCAL: &str = "publisher-local-secret-publisher-local";
const PUB_REMOTE: &str = "publisher-remote-secret-publisher-remote";

const REG_A: &str = "11111111-1111-4111-8111-111111111111";
const REG_B: &str = "22222222-2222-4222-8222-222222222222";
const EV1: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const EV2: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const TOK_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TOK_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TOK_C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

type Call = (String, String, String, String);

#[derive(Default)]
struct Fake {
    /// Every attempt: (token, registration, event, kind).
    attempts: Mutex<Vec<Call>>,
    /// Scripted outcomes per token; an empty script means success.
    script: Mutex<HashMap<String, VecDeque<Result<bool, &'static str>>>>,
}

impl Fake {
    fn script(&self, token: &str, outcomes: Vec<Result<bool, &'static str>>) {
        self.script.lock().expect("lock").insert(token.into(), outcomes.into());
    }

    fn attempts(&self) -> Vec<Call> {
        self.attempts.lock().expect("lock").clone()
    }

    fn attempts_for(&self, token: &str) -> usize {
        self.attempts().iter().filter(|c| c.0 == token).count()
    }
}

struct Shared(Arc<Fake>);

impl Deliver for Shared {
    async fn send(&self, target: &Target, registration: &str, event: &str, kind: &str) -> Result<bool> {
        let key = match target {
            Target::Apns { token } => token.as_str(),
            Target::Web { endpoint, .. } => endpoint.as_str(),
        };
        self.0.attempts.lock().expect("lock").push((key.into(), registration.into(), event.into(), kind.into()));
        let next = self.0.script.lock().expect("lock").get_mut(key).and_then(|q| q.pop_front());
        match next {
            None => Ok(true),
            Some(Ok(v)) => Ok(v),
            Some(Err(m)) => Err(anyhow!(m)),
        }
    }
}

struct Env {
    addr: std::net::SocketAddr,
    fake: Arc<Fake>,
    task: tokio::task::JoinHandle<()>,
    _dir: mu_testutil::TempDir,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start() -> Env {
    start_with_web(None).await
}

async fn start_with_web(web: Option<(&str, Option<&str>)>) -> Env {
    let dir = mu_testutil::tmp();
    let store = Store::open(&dir.path().join("p.db")).expect("store");
    let fake = Arc::new(Fake::default());
    let mut broker = Broker::new(
        store,
        vec![Publisher::new("laptop", "", PUB_LOCAL), Publisher::new("devbox", "devbox.example", PUB_REMOTE)],
        ENROLL,
        Shared(fake.clone()),
    );
    if let Some((key, url)) = web {
        broker = broker.with_web_push(key.into(), url.map(str::to_owned));
    }
    let broker = Arc::new(broker);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let task = tokio::spawn(async move {
        let _ = http::serve(listener, broker).await;
    });
    Env { addr, fake, task, _dir: dir }
}

async fn raw(env: &Env, method: &str, path: &str, bearer: Option<&str>, body: &str) -> (u16, Value) {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: broker\r\nConnection: close\r\n");
    if let Some(b) = bearer {
        req.push_str(&format!("Authorization: Bearer {b}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    let mut s = TcpStream::connect(env.addr).await.expect("connect");
    let _ = s.write_all(req.as_bytes()).await;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match s.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let text = String::from_utf8(buf).expect("utf8");
    let status = text.split(' ').nth(1).expect("status").parse().expect("status code");
    let body = text.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn post(env: &Env, op: &str, bearer: &str, body: Value) -> (u16, Value) {
    raw(env, "POST", &format!("/v1/{op}"), Some(bearer), &body.to_string()).await
}

async fn enroll(env: &Env, reg: &str, token: &str) {
    let (s, v) = post(env, "enroll", ENROLL, json!({"registration": reg, "token": token})).await;
    assert_eq!((s, v), (200, json!({})));
}

async fn publish(env: &Env, bearer: &str, event: &str, kind: &str) -> (u16, Value) {
    post(env, "publish", bearer, json!({"event": event, "session": "s1", "kind": kind})).await
}

#[tokio::test]
async fn publish_delivers_a_generic_alert_and_resolve_returns_the_publishers_source() {
    let env = start().await;
    enroll(&env, REG_A, TOK_A).await;

    assert_eq!(publish(&env, PUB_REMOTE, EV1, "input").await, (200, json!({})));
    assert_eq!(env.fake.attempts(), vec![(TOK_A.into(), REG_A.into(), EV1.into(), "input".into())]);
    let (s, v) = post(&env, "resolve", ENROLL, json!({"registration": REG_A, "event": EV1})).await;
    assert_eq!((s, v), (200, json!({"source": "devbox.example", "session": "s1"})));

    assert_eq!(publish(&env, PUB_LOCAL, EV2, "idle").await.0, 200);
    let (_, v) = post(&env, "resolve", ENROLL, json!({"registration": REG_A, "event": EV2})).await;
    assert_eq!(v, json!({"source": "", "session": "s1"}), "empty source means local");

    let (s, _) = post(&env, "resolve", ENROLL, json!({"registration": REG_B, "event": EV1})).await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn each_credential_serves_only_its_own_operations() {
    let env = start().await;
    let enroll_body = json!({"registration": REG_A, "token": TOK_A});
    let publish_body = json!({"event": EV1, "session": "s", "kind": "idle"});

    assert_eq!(post(&env, "enroll", PUB_LOCAL, enroll_body.clone()).await.0, 401);
    assert_eq!(post(&env, "publish", ENROLL, publish_body.clone()).await.0, 401);
    assert_eq!(post(&env, "publish", "wrong-secret-wrong-secret-wrong-secret", publish_body.clone()).await.0, 401);
    assert_eq!(raw(&env, "POST", "/v1/enroll", None, &enroll_body.to_string()).await.0, 401);
    assert_eq!(post(&env, "resolve", PUB_REMOTE, json!({"registration": REG_A, "event": EV1})).await.0, 401);
    assert!(env.fake.attempts().is_empty());
}

#[tokio::test]
async fn rejects_bad_routes_methods_and_payloads() {
    let env = start().await;
    assert_eq!(raw(&env, "GET", "/v1/enroll", Some(ENROLL), "").await.0, 405);
    assert_eq!(raw(&env, "POST", "/v1/nope", Some(ENROLL), "{}").await.0, 404);
    assert_eq!(raw(&env, "POST", "/v2/enroll", Some(ENROLL), "{}").await.0, 404);

    assert_eq!(post(&env, "enroll", ENROLL, json!({"registration": "not-a-uuid", "token": TOK_A})).await.0, 400);
    assert_eq!(post(&env, "enroll", ENROLL, json!({"registration": REG_A, "token": "xyz"})).await.0, 400);
    assert_eq!(post(&env, "enroll", ENROLL, json!({"registration": REG_A, "token": TOK_A, "extra": 1})).await.0, 400);
    assert_eq!(raw(&env, "POST", "/v1/enroll", Some(ENROLL), "not json").await.0, 400);
    assert_eq!(publish(&env, PUB_LOCAL, EV1, "ring").await.0, 400);
    assert_eq!(publish(&env, PUB_LOCAL, "nope", "idle").await.0, 400);
    assert_eq!(post(&env, "publish", PUB_LOCAL, json!({"event": EV1, "session": "", "kind": "idle"})).await.0, 400);
}

#[tokio::test]
async fn rejects_oversized_bodies() {
    let env = start().await;
    let big = json!({"registration": REG_A, "token": TOK_A, "pad": "x".repeat(http::MAX_BODY_BYTES)});
    let (s, v) = post(&env, "enroll", ENROLL, big).await;
    assert_eq!((s, v), (413, json!({"error": "too_large"})));
    let big_session = "s".repeat(http::MAX_BODY_BYTES);
    let (s, _) = post(&env, "publish", PUB_LOCAL, json!({"event": EV1, "session": big_session, "kind": "idle"})).await;
    assert_eq!(s, 413);
    assert!(env.fake.attempts().is_empty());
}

#[tokio::test]
async fn refresh_cannot_create_and_revoked_ids_stay_dead() {
    let env = start().await;
    let (s, _) = post(&env, "refresh", ENROLL, json!({"registration": REG_A, "token": TOK_A})).await;
    assert_eq!(s, 404);

    enroll(&env, REG_A, TOK_A).await;
    let (s, _) = post(&env, "refresh", ENROLL, json!({"registration": REG_A, "token": TOK_B})).await;
    assert_eq!(s, 200);
    publish(&env, PUB_LOCAL, EV1, "idle").await;
    assert_eq!(env.fake.attempts_for(TOK_B), 1, "refresh replaced the token");
    assert_eq!(env.fake.attempts_for(TOK_A), 0);

    assert_eq!(post(&env, "remove", ENROLL, json!({"registration": REG_A})).await, (200, json!({})));
    assert_eq!(post(&env, "remove", ENROLL, json!({"registration": REG_A})).await.0, 200, "idempotent");
    let (s, v) = post(&env, "enroll", ENROLL, json!({"registration": REG_A, "token": TOK_A})).await;
    assert_eq!((s, v), (409, json!({"error": "revoked"})));
    assert_eq!(post(&env, "refresh", ENROLL, json!({"registration": REG_A, "token": TOK_A})).await.0, 409);
    let (s, _) = post(&env, "resolve", ENROLL, json!({"registration": REG_A, "event": EV1})).await;
    assert_eq!(s, 404, "removal drops resolvable events");
}

#[tokio::test]
async fn duplicate_enrollment_is_idempotent_and_a_reused_token_supersedes_the_old_registration() {
    let env = start().await;
    enroll(&env, REG_A, TOK_A).await;
    enroll(&env, REG_A, TOK_A).await;
    publish(&env, PUB_LOCAL, EV1, "idle").await;
    assert_eq!(env.fake.attempts_for(TOK_A), 1, "one device, one alert");

    enroll(&env, REG_B, TOK_A).await;
    publish(&env, PUB_LOCAL, EV2, "idle").await;
    let to_a: Vec<_> = env.fake.attempts().into_iter().filter(|c| c.2 == EV2).collect();
    assert_eq!(to_a.len(), 1);
    assert_eq!(to_a[0].1, REG_B);
    let (s, _) = post(&env, "enroll", ENROLL, json!({"registration": REG_A, "token": TOK_C})).await;
    assert_eq!(s, 409, "superseded registration is revoked");
}

#[tokio::test]
async fn transient_failure_is_retried_without_resending_successes() {
    let env = start().await;
    enroll(&env, REG_A, TOK_A).await;
    enroll(&env, REG_B, TOK_B).await;
    env.fake.script(TOK_B, vec![Err("apns unavailable")]);

    let (s, v) = publish(&env, PUB_LOCAL, EV1, "input").await;
    assert_eq!((s, v), (503, json!({"error": "delivery_failed"})));
    assert_eq!((env.fake.attempts_for(TOK_A), env.fake.attempts_for(TOK_B)), (1, 1));

    assert_eq!(publish(&env, PUB_LOCAL, EV1, "input").await.0, 200);
    assert_eq!(env.fake.attempts_for(TOK_A), 1, "success not re-sent");
    assert_eq!(env.fake.attempts_for(TOK_B), 2);

    assert_eq!(publish(&env, PUB_LOCAL, EV1, "input").await.0, 200);
    assert_eq!(env.fake.attempts().len(), 3, "a completed event is a no-op");
}

#[tokio::test]
async fn a_permanently_bad_token_is_invalidated_until_refreshed() {
    let env = start().await;
    enroll(&env, REG_A, TOK_A).await;
    env.fake.script(TOK_A, vec![Ok(false)]);

    assert_eq!(publish(&env, PUB_LOCAL, EV1, "idle").await.0, 200, "nothing to retry");
    assert_eq!(publish(&env, PUB_LOCAL, EV1, "idle").await.0, 200);
    assert_eq!(publish(&env, PUB_LOCAL, EV2, "idle").await.0, 200);
    assert_eq!(env.fake.attempts_for(TOK_A), 1, "invalid token is never tried again");

    let (s, _) = post(&env, "refresh", ENROLL, json!({"registration": REG_A, "token": TOK_C})).await;
    assert_eq!(s, 200, "the registration survives for a new token");
    let ev3 = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    publish(&env, PUB_LOCAL, ev3, "idle").await;
    assert_eq!(env.fake.attempts_for(TOK_C), 1);
}

#[tokio::test]
async fn web_push_pairing_subscribes_delivers_and_serves_pwa_assets() {
    // Valid RFC 8291 subscriber keypair from the Appendix A test vector.
    let p256dh = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    let auth = "BTBZMqHH6r4Tts7J_aSIgg";
    let endpoint = "https://web.push.apple.com/sub/test-device";

    let disabled = start().await;
    assert_eq!(raw(&disabled, "GET", "/", None, "").await.0, 404);
    assert_eq!(raw(&disabled, "GET", "/web/vapid-key", None, "").await.0, 404);
    assert_eq!(post(&disabled, "pair", ENROLL, json!({"registration": REG_A})).await.0, 404);

    let env = start_with_web(Some(("TEST_VAPID_PUB_KEY", Some("https://push.example.com")))).await;
    assert_eq!(raw(&env, "GET", "/", None, "").await.0, 200);
    assert_eq!(raw(&env, "GET", "/sw.js", None, "").await.0, 200);
    assert_eq!(raw(&env, "GET", "/manifest.webmanifest", None, "").await.0, 200);
    assert_eq!(raw(&env, "GET", "/open", None, "").await.0, 200);
    assert_eq!(raw(&env, "GET", "/web/vapid-key", None, "").await, (200, json!({"public_key": "TEST_VAPID_PUB_KEY"})));

    // Pairing requires the enrollment credential, not a publisher credential.
    assert_eq!(post(&env, "pair", PUB_LOCAL, json!({"registration": REG_A})).await.0, 401);
    let (s, pair_resp) = post(&env, "pair", ENROLL, json!({"registration": REG_A})).await;
    assert_eq!(s, 200);
    let code = pair_resp["code"].as_str().expect("code");
    assert_eq!(pair_resp["url"], "https://push.example.com");

    // Subscribe via PWA endpoint using the pairing code (no bearer token needed).
    let sub = json!({"code": code, "endpoint": endpoint, "p256dh": p256dh, "auth": auth});
    let (s, v) = raw(&env, "POST", "/web/subscribe", None, &sub.to_string()).await;
    assert_eq!((s, v), (200, json!({"ok": true})));

    // Reusing the code fails.
    assert_eq!(raw(&env, "POST", "/web/subscribe", None, &sub.to_string()).await.0, 401);

    // Publish delivers to the Web Push endpoint and resolves over SSH.
    assert_eq!(publish(&env, PUB_REMOTE, EV1, "input").await, (200, json!({})));
    assert_eq!(env.fake.attempts(), vec![(endpoint.into(), REG_A.into(), EV1.into(), "input".into())]);
    let (s, v) = post(&env, "resolve", ENROLL, json!({"registration": REG_A, "event": EV1})).await;
    assert_eq!((s, v), (200, json!({"source": "devbox.example", "session": "s1"})));

    // Permanent 410/404 invalidates the Web Push target.
    env.fake.script(endpoint, vec![Ok(false)]);
    assert_eq!(publish(&env, PUB_LOCAL, EV2, "idle").await.0, 200);
    let ev3 = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    assert_eq!(publish(&env, PUB_LOCAL, ev3, "idle").await.0, 200);
    assert_eq!(env.fake.attempts_for(endpoint), 2, "invalidated web endpoint is not tried again");
}
