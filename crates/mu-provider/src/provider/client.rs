use super::custom::{self, Registry};
use super::endpoint;
use super::gateway_models::load_cache;
use super::providers::{Credential, DirectProvider, direct_spec, native_def};
use super::refusal_dump;
use super::retry;
use super::types::{Auth, Decoder, ProviderError, Request, StreamEvent};
use super::wire::{self, WireFormat};
use crate::auth::chatgpt::{self, oauth::RefreshError};
use crate::net::{self, host_of};
use anyhow::Result;
use futures_util::StreamExt;
use mu_base::config::{CacheRetention, Configs};
#[cfg(any(test, feature = "test-support"))]
use mu_base::message::Block;
use mu_base::message::Message;
use mu_base::message::SYSTEM_DYNAMIC_BOUNDARY;
use mu_base::models::{self, GatewayModel, ModelSpec, Thinking};
use serde_json::{Value, json};
#[cfg(test)]
use std::cell::Cell;
use std::cell::{OnceCell, RefCell};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::rc::Rc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Where one request goes: the gateway on loopback, or a provider's own API.
pub(crate) struct Route {
    pub base: String,
    pub auth: Auth,
    /// The provider whose own API this is; `None` for the gateway.
    pub def: Option<DirectProvider>,
}

impl Route {
    pub fn is_direct(&self) -> bool {
        self.def.is_some()
    }

    /// Direct to OpenAI's own endpoint: a proxy standing in for it may refuse its newer fields.
    pub(crate) fn is_openai(&self) -> bool {
        self.is_direct() && self.base.trim_end_matches('/') == chatgpt::API_BASE
    }

    /// Names the peer in connect errors.
    fn peer(&self) -> String {
        if self.is_direct() { host_of(&self.base) } else { format!("gateway at {}", self.base) }
    }

    fn idle_peer(&self) -> String {
        if self.is_direct() { host_of(&self.base) } else { "the gateway".into() }
    }
}

/// Appends one JSON line per model request to `$MU_DUMP_REQUESTS`, for debugging. Only the shape of
/// the request is written: the system prompt, messages and tools are counted, not logged.
fn dump_request(req: &Request, body: &Value) {
    let Some(path) = std::env::var_os("MU_DUMP_REQUESTS").filter(|p| !p.is_empty()) else { return };
    let mut line = json!({
        "ts": mu_base::message::now_ms(),
        "model": req.model.id,
        "max_tokens": body["max_tokens"],
        "thinking": body["thinking"],
        "output_config": body.get("output_config").cloned().unwrap_or(Value::Null),
        "mu_level": req.thinking.get().as_str(),
        "system_chars": req.system.len(),
        "messages": req.messages.len(),
        "tools": req.tools.len(),
    });
    if req.model.native {
        line["api"] = req.model.api.as_str().into();
        line["reasoning"] = body.get("reasoning").or(body.get("reasoning_effort")).cloned().unwrap_or(Value::Null);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

pub(super) struct Endpoint {
    pub(super) base: String,
    pub(super) token: String,
}

/// No bytes for this long on a response stream: treat the connection as dead and retry.
const STREAM_IDLE: Duration = Duration::from_secs(90);

/// The model-list refresh before a gateway request only updates the cache; a slow gateway must not hold the turn.
const MODEL_REFRESH: Duration = Duration::from_secs(10);

#[cfg(test)]
pub(crate) fn no_gateway() -> endpoint::GatewaySource {
    endpoint::GatewaySource::new(endpoint::start_fn(|| async {
        Err::<(String, String), String>("no gateway in tests".into())
    }))
}

pub struct Providers {
    cfg: RefCell<Rc<Configs>>,
    pub(super) client: OnceCell<reqwest::Client>,
    pub(super) gw_models: RefCell<Option<Vec<GatewayModel>>>,
    /// `gw_models` came from the running gateway, not the on-disk cache.
    pub(super) gw_fresh: std::cell::Cell<bool>,
    pub(super) gateway: endpoint::GatewaySource,
    pub(super) store: crate::auth::store::Store,
    /// The profile's custom endpoints, beside the key store.
    pub(super) registry: Registry,
    /// Test seam: scripted replies, popped in order by `stream`.
    #[cfg(any(test, feature = "test-support"))]
    pub scripted: RefCell<std::collections::VecDeque<Result<Message, ProviderError>>>,
    /// The model and thinking level of each request a scripted reply answered.
    #[cfg(any(test, feature = "test-support"))]
    pub scripted_requests: RefCell<Vec<(String, Thinking)>>,
    /// Test seam: once the scripted replies are exhausted, wait for a cancel.
    #[cfg(any(test, feature = "test-support"))]
    pub scripted_wait_for_cancel: std::cell::Cell<bool>,
    /// Overrides the shared prompt-cache key in tests.
    #[cfg(any(test, feature = "test-support"))]
    pub scripted_head_key: RefCell<Option<String>>,
}

impl Providers {
    /// The current configuration snapshot.
    pub fn cfg(&self) -> Rc<Configs> {
        self.cfg.borrow().clone()
    }

    /// Replaces the configuration snapshot and returns the previous one.
    pub fn set_cfg(&self, cfg: Rc<Configs>) -> Rc<Configs> {
        self.cfg.replace(cfg)
    }

    /// Whether `provider` has a custom base URL, where the direct API limits may not apply.
    pub fn reroutes(&self, provider: &str) -> bool {
        self.store.get(provider).is_some_and(|e| e.base_url.is_some())
    }

    /// Looks up a running gateway without starting one; for the quota tracker.
    pub fn gateway_peek_fn(&self) -> endpoint::PeekFn {
        self.gateway.peek_fn()
    }

    /// The gateway's price list as JSON text, for `model::pricing`.
    pub fn gateway_prices(&self) -> endpoint::BoxPrices {
        self.gateway.prices()
    }

    pub fn new(cfg: Rc<Configs>, gateway: endpoint::GatewaySource) -> Self {
        Self::with_store(cfg, gateway, crate::auth::store::Store::new())
    }

    /// `new` with the key store inside the test `MU_HOME`, never the real profile's.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests(cfg: Rc<Configs>, gateway: endpoint::GatewaySource) -> Self {
        Self::with_store(cfg, gateway, crate::auth::store::Store::at(mu_testutil::home().join("auth.json")))
    }

    /// `for_tests` with a key store at `auth`, so a test that saves or removes keys cannot
    /// disturb another's.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests_with_auth(cfg: Rc<Configs>, gateway: endpoint::GatewaySource, auth: std::path::PathBuf) -> Self {
        Self::with_store(cfg, gateway, crate::auth::store::Store::at(auth))
    }

    pub(super) fn with_store(
        cfg: Rc<Configs>,
        gateway: endpoint::GatewaySource,
        store: crate::auth::store::Store,
    ) -> Self {
        let registry = Registry::at(store.path().with_file_name("providers.toml"));
        Self {
            cfg: RefCell::new(cfg),
            client: OnceCell::new(),
            gw_models: RefCell::new(load_cache()),
            gw_fresh: std::cell::Cell::new(false),
            gateway,
            store,
            registry,
            #[cfg(any(test, feature = "test-support"))]
            scripted: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            scripted_requests: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            scripted_wait_for_cancel: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            scripted_head_key: Default::default(),
        }
    }

    /// One shared client: a 10 s connect timeout, no redirects, no overall timeout (streams are
    /// long-lived; `STREAM_IDLE` guards them instead). A builder failure is returned, never replaced by
    /// a default client, which would follow redirects with the key attached.
    pub(super) fn client(&self) -> reqwest::Result<&reqwest::Client> {
        if let Some(c) = self.client.get() {
            return Ok(c);
        }
        let client = net::http_client()?;
        Ok(self.client.get_or_init(|| client))
    }

    pub fn store(&self) -> &crate::auth::store::Store {
        &self.store
    }

    /// The custom endpoints this profile defines; read fresh on each use.
    pub fn custom_registry(&self) -> &Registry {
        &self.registry
    }

    /// Resolves a selector. A malformed `providers.toml` fails every resolution until it is
    /// fixed: it never reads as "no custom endpoints", nor routes a custom id to the gateway.
    pub fn resolve(&self, sel: &str) -> Result<(ModelSpec, Option<Thinking>)> {
        self.resolve_with_config(sel, &self.cfg())
    }

    /// Resolve against freshly read profile settings without replacing the running agent's snapshot.
    pub fn resolve_with_config(&self, sel: &str, cfg: &Configs) -> Result<(ModelSpec, Option<Thinking>)> {
        let custom = self.registry.snapshot()?;
        let failure = RefCell::new(None);
        let locked = std::cell::Cell::new(false);
        let direct = |p: &str, m: &str| {
            if p == models::CLAUDE_CODE_PROVIDER {
                let mut spec = ModelSpec::claude_code(m);
                spec.context_window = crate::model::claude_models::window(&cfg.mu.claude, m)?;
                return Some(spec);
            }
            if p == models::ANTIGRAVITY_PROVIDER {
                return crate::model::catalog::antigravity_spec(m);
            }
            if p == models::CODEX_PROVIDER {
                let mut spec = crate::model::catalog::codex_spec(m).unwrap_or_else(|| ModelSpec::codex(m));
                if let Some(listed) =
                    crate::model::codex_models::models(&cfg.mu.codex).iter().find(|x| x.id == m || x.model == m)
                {
                    let efforts = listed.efforts();
                    if !efforts.is_empty() {
                        spec.thinking.efforts = efforts;
                    }
                }
                return Some(spec);
            }
            // A locked key store cannot say whether this provider has a key, so it must not fall through to the gateway.
            if native_def(p).is_some() && self.store.is_locked() {
                locked.set(true);
                return None;
            }
            if let Some(c) = custom.get(p) {
                let listed = crate::model::discovery::custom_find(c, m)
                    .map_or((None, None), |r| (r.context_length, r.max_completion_tokens));
                return match c.spec(m, listed) {
                    Ok(s) => Some(s),
                    Err(e) => {
                        failure.borrow_mut().get_or_insert(e);
                        None
                    }
                };
            }
            if p == chatgpt::PROVIDER_ID {
                let account = self.store.chatgpt_account().filter(|a| a.plan_usage())?;
                let mut spec = direct_spec(p, m)?;
                if let Some(window) = crate::model::chatgpt_models::cached(&account.subject)
                    .into_iter()
                    .find(|row| row.slug == m)
                    .and_then(|row| row.context_window)
                {
                    spec.context_window = window;
                }
                return Some(spec);
            }
            self.is_direct(p).then(|| direct_spec(p, m)).flatten()
        };
        let resolved = models::resolve(sel, cfg, self.gw_models.borrow().as_deref(), &direct);
        if locked.get() {
            return Err(mu_common::sealed::SealedError::Locked.into());
        }
        let (spec, level) = resolved?;
        if let Some(e) = failure.into_inner() {
            return Err(e);
        }
        if custom.contains_key(&spec.provider)
            && (spec.context_window == 0 || spec.max_output == 0 || spec.max_output > spec.context_window)
        {
            return Err(anyhow::anyhow!(
                "{}: output limit {} must be positive and at most the context window {} (check models.toml)",
                spec.id,
                spec.max_output,
                spec.context_window
            ));
        }
        // The ChatGPT plan is never sent through the gateway; without a usable sign-in it has no spec.
        if spec.provider == chatgpt::PROVIDER_ID && !spec.native {
            return Err(anyhow::anyhow!(self.chatgpt_sign_in_needed()));
        }
        Ok((spec, level))
    }

    /// The known maximum for `id`, without configuration overrides or generic fallback limits.
    pub fn max_context_window(&self, id: &str) -> Option<u32> {
        let (provider, model) = id.split_once('/')?;
        match provider {
            models::CLAUDE_CODE_PROVIDER => {
                return crate::model::claude_models::window(&self.cfg().mu.claude, model);
            }
            models::ANTIGRAVITY_PROVIDER => return crate::model::catalog::antigravity_row(model)?.context_window,
            // Codex reports its window at runtime; the API catalogue describes a different route.
            models::CODEX_PROVIDER => return None,
            _ => {}
        }
        if native_def(provider).is_some() && self.store.is_locked() {
            return None;
        }
        if let Some(c) = self.registry.get(provider).ok()? {
            return crate::model::discovery::custom_find(&c, model)?.context_length;
        }
        if provider == chatgpt::PROVIDER_ID {
            let account = self.store.chatgpt_account().filter(|a| a.plan_usage())?;
            let row = crate::model::chatgpt_models::cached(&account.subject).into_iter().find(|r| r.slug == model)?;
            return row.max_context_window;
        }
        if self.is_direct(provider) {
            return crate::model::discovery::find(provider, model)
                .and_then(|d| d.context_length)
                .or_else(|| crate::model::catalog::row(provider, model)?.context_window);
        }
        self.gw_models.borrow().as_ref()?.iter().find(|m| m.id == id)?.context_length
    }

    fn chatgpt_sign_in_needed(&self) -> String {
        let id = chatgpt::PROVIDER_ID;
        if self.store.chatgpt_account().is_some_and(|a| a.signed_in()) {
            format!(
                "the ChatGPT sign-in does not include plan usage; sign in again with /login (or `mu auth login {id}`)"
            )
        } else {
            format!("{id} models need a ChatGPT sign-in: sign in with /login or `mu auth login {id}`")
        }
    }

    /// Resolves the credentials and route exactly as a direct request would, without sending a prompt.
    pub async fn check_direct_route(&self, model: &ModelSpec) -> Result<(), ProviderError> {
        self.route(model, false).await.map(|_| ())
    }

    pub(super) async fn endpoint(&self) -> Result<Endpoint, ProviderError> {
        let (base, token) = self.gateway.endpoint().await.map_err(|e| ProviderError::Fatal(e.to_string()))?;
        Ok(Endpoint { base, token })
    }

    /// Where a request for `m` goes. `refresh` forces a new ChatGPT access token (after a 401).
    async fn route(&self, m: &ModelSpec, refresh: bool) -> Result<Route, ProviderError> {
        if m.is_claude_code() {
            return Err(ProviderError::Fatal(format!(
                "model `{}` uses the Claude Code runtime and cannot be sent through the HTTP provider client",
                m.id
            )));
        }
        if m.is_antigravity() {
            return Err(ProviderError::Fatal(format!(
                "model `{}` uses the Antigravity ACP runtime and cannot be sent through the HTTP provider client",
                m.id
            )));
        }
        if m.is_codex() {
            return Err(ProviderError::Fatal(format!(
                "model `{}` uses the Codex app-server runtime and cannot be sent through the HTTP provider client",
                m.id
            )));
        }
        if m.native {
            let Some(def) = native_def(&m.provider) else { return self.custom_route(m).await };
            if def.kind == Credential::ChatgptPlan {
                let access = self.store.chatgpt_access(refresh).await.map_err(route_error)?;
                let base = self.store.chatgpt_api_base();
                return Ok(Route { base, auth: Auth::Bearer(access.token), def: Some(DirectProvider::Builtin(def)) });
            }
            let r = self.store.resolve(&m.provider).await.map_err(|e| ProviderError::Fatal(e.to_string()))?;
            let base = r.base_url.unwrap_or_else(|| def.base_url.to_string());
            return Ok(Route { base, auth: Auth::for_def(def, &r.key), def: Some(DirectProvider::Builtin(def)) });
        }
        let ep = self.endpoint().await.map_err(|e| match e {
            ProviderError::Fatal(why) => {
                ProviderError::Fatal(format!("model `{}` goes through the gateway: {why}", m.id))
            }
            other => other,
        })?;
        let base = if m.api == models::Api::OpenAiResponses { format!("{}/v1", ep.base) } else { ep.base };
        Ok(Route { base, auth: Auth::Bearer(ep.token), def: None })
    }

    /// A custom endpoint's route, from its definition as the file holds it now. Never the gateway:
    /// a removed definition, an unreadable file or a missing key fails the request here.
    async fn custom_route(&self, m: &ModelSpec) -> Result<Route, ProviderError> {
        let fatal = |e: anyhow::Error| ProviderError::Fatal(format!("{e:#}"));
        let c =
            self.registry.get(&m.provider).map_err(fatal)?.ok_or_else(|| {
                ProviderError::Fatal(format!("custom provider `{}` is no longer configured", m.provider))
            })?;
        let base = custom::check_base_url(&c.base_url).map_err(fatal)?;
        let auth = match c.credential(&self.store).await.map_err(fatal)? {
            Some(key) => Auth::Bearer(key),
            None => Auth::None,
        };
        Ok(Route { base, auth, def: Some(DirectProvider::Custom(c)) })
    }

    pub async fn stream(
        &self,
        req: &Request<'_>,
        cancel: &CancellationToken,
        ev: &mut dyn FnMut(StreamEvent),
    ) -> Result<Message, ProviderError> {
        self.stream_inner(req, cancel, ev, None, Replay::Watched { next_model: false }).await
    }

    /// One inference without further transport retries, e.g. for a temporary effort override.
    pub async fn stream_once(
        &self,
        req: &Request<'_>,
        cancel: &CancellationToken,
        ev: &mut dyn FnMut(StreamEvent),
    ) -> Result<Message, ProviderError> {
        self.stream_inner(req, cancel, ev, None, Replay::Once).await
    }

    /// `stream` for a caller that shows nothing until the reply is whole, so that any failed attempt
    /// can be replayed.
    pub(crate) async fn stream_unwatched(
        &self,
        req: &Request<'_>,
        cancel: &CancellationToken,
    ) -> Result<Message, ProviderError> {
        self.stream_inner(req, cancel, &mut |_| {}, None, Replay::Free).await
    }

    /// Returns a coordination key only for requests eligible for a shared prompt cache.
    pub async fn prompt_cache_head_key(&self, req: &Request<'_>) -> Option<String> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(key) = self.scripted_head_key.borrow().clone() {
            return Some(key);
        }
        if self.cfg().mu.providers.cache_retention == CacheRetention::None
            || !wire::openai_responses::shares_prompt_cache_head(req.model)
        {
            return None;
        }
        if !self.route(req.model, false).await.ok()?.is_openai() {
            return None;
        }
        Some(head_key(req))
    }

    /// `stream` under a failover chain. `next_model`: another model follows this one in it.
    pub async fn stream_with_rate_limit(
        &self,
        req: &Request<'_>,
        cancel: &CancellationToken,
        ev: &mut dyn FnMut(StreamEvent),
        threshold: Duration,
        next_model: bool,
    ) -> Result<Message, ProviderError> {
        self.stream_inner(req, cancel, ev, Some(threshold), Replay::Watched { next_model }).await
    }

    async fn stream_inner(
        &self,
        req: &Request<'_>,
        cancel: &CancellationToken,
        ev: &mut dyn FnMut(StreamEvent),
        threshold: Option<Duration>,
        replay: Replay,
    ) -> Result<Message, ProviderError> {
        #[cfg(any(test, feature = "test-support"))]
        {
            let next = self.scripted.borrow_mut().pop_front();
            if let Some(r) = next {
                self.scripted_requests.borrow_mut().push((req.model.id.clone(), req.thinking.get()));
                // Streams text blocks as the real provider does, so rendering can be tested.
                if let Ok(Message::Assistant { content, .. }) = &r {
                    for b in content {
                        if let Block::Text { text } = b {
                            ev(StreamEvent::Text(text));
                        }
                    }
                }
                return r;
            }
            if self.scripted_wait_for_cancel.get() {
                cancel.cancelled().await;
                return Err(ProviderError::Aborted);
            }
        }
        if req.model.is_unselected() {
            return Err(ProviderError::Fatal("no model chosen: pick one with /model".into()));
        }
        if !req.model.native && !self.gw_fresh.get() {
            tokio::select! {
                _ = tokio::time::timeout(MODEL_REFRESH, self.gateway_models()) => {}
                _ = cancel.cancelled() => return Err(ProviderError::Aborted),
            }
        }
        // The first request may have just discovered (or lost) the gateway's Codex ladder.
        let mut model;
        let updated;
        let req = if !req.model.native && req.model.provider == "openai-codex" {
            model = req.model.clone();
            // A successful refresh can also drop the model from the list entirely.
            if let Some(row) = self.gw_models.borrow().as_ref().and_then(|r| r.iter().find(|g| g.id == model.id)) {
                row.apply_codex_efforts(&mut model);
            } else {
                model.api = models::Api::AnthropicMessages;
            }
            updated = Request { model: &model, thinking: req.thinking.clone(), ..*req };
            &updated
        } else {
            req
        };
        let cfg = self.cfg();
        let max_attempts = if matches!(replay, Replay::Once) { 1 } else { cfg.mu.retry.max_attempts() };
        let mut attempt = 1;
        let mut rekeyed = false;
        let mut drop_retried = false;
        loop {
            let (mut reasoned, mut shown) = (false, false);
            let mut watch = |e: StreamEvent| {
                match &e {
                    StreamEvent::Thinking(_) => reasoned = true,
                    StreamEvent::Text(t) => shown |= !t.trim().is_empty(),
                    StreamEvent::ToolCallStart { .. } | StreamEvent::ToolCallDelta { .. } => shown = true,
                    _ => {}
                }
                ev(e);
            };
            let result = self.attempt(req, cancel, &mut watch, &mut rekeyed, threshold.is_some()).await;
            let result = result.map_err(retry::refusal_is_final);
            if let Replay::Watched { next_model } = replay
                && let Err(ProviderError::Retryable { msg, .. }) = &result
                && retry::stream_drop("", msg)
            {
                // Replaying would repeat what the user already read, or a call they saw announced.
                if shown {
                    return Err(ProviderError::Fatal(format!("{msg} (not retried: the reply was already shown)")));
                }
                // One more try on this model after it got as far as reasoning, then the next one.
                if next_model && (!reasoned || drop_retried || attempt >= max_attempts) {
                    return Err(ProviderError::Dropped(msg.clone()));
                }
                drop_retried |= reasoned;
            }
            match result {
                Err(ProviderError::RateLimit { msg, retry_after }) => {
                    let retry_after = retry_after.or_else(|| retry::hint(&msg));
                    if let Some(limit) = threshold {
                        let retry_limit = cfg.mu.retry.policy(&req.model.provider).limit(retry::context_fill(req));
                        if retry_after.is_none_or(|d| d > limit || d > retry_limit) || attempt >= max_attempts {
                            return Err(ProviderError::RateLimit { msg, retry_after });
                        }
                    } else {
                        let limit = cfg.mu.retry.policy(&req.model.provider).limit(retry::context_fill(req));
                        if let Some(e) = retry::too_long(retry_after, limit) {
                            return Err(e);
                        }
                        if attempt >= max_attempts {
                            return Err(ProviderError::Retryable { msg, retry_after });
                        }
                    }
                    let delay = retry::backoff(attempt, retry_after);
                    ev(StreamEvent::Retry { attempt, max_attempts, delay, reason: msg });
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = cancel.cancelled() => return Err(ProviderError::Aborted),
                    }
                    attempt += 1;
                }
                Err(ProviderError::Retryable { msg, retry_after }) if attempt < max_attempts => {
                    // A relayed error carries its wait in the text; it is held to the same limit as a header.
                    let retry_after = retry_after.or_else(|| retry::hint(&msg));
                    if retry_after.is_some() {
                        let limit = cfg.mu.retry.policy(&req.model.provider).limit(retry::context_fill(req));
                        if let Some(e) = retry::too_long(retry_after, limit) {
                            return Err(e);
                        }
                    }
                    let delay = retry::backoff(attempt, retry_after);
                    ev(StreamEvent::Retry { attempt, max_attempts, delay, reason: msg });
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = cancel.cancelled() => return Err(ProviderError::Aborted),
                    }
                    attempt += 1;
                }
                r => return r,
            }
        }
    }

    async fn attempt(
        &self,
        req: &Request<'_>,
        cancel: &CancellationToken,
        ev: &mut dyn FnMut(StreamEvent),
        rekeyed: &mut bool,
        failover: bool,
    ) -> Result<Message, ProviderError> {
        let route = tokio::select! {
            r = self.route(req.model, *rekeyed) => r?,
            _ = cancel.cancelled() => return Err(ProviderError::Aborted),
        };
        let format = wire::select(req.model, &route, self.cfg().mu.providers.cache_retention);
        let tree = format.body(req);
        dump_request(req, &tree);
        // The JSON tree is a second copy of the whole history: drop it before the request is sent.
        let body = tree.to_string();
        let dump = (req.model.api == models::Api::AnthropicMessages && self.cfg().mu.providers.anthropic.dump_refusals)
            .then(|| refusal_dump::RefusalDump::new(tree, &route.auth));
        let rb = self.build(req, &route, format.as_ref(), body)?;
        let resp = send(rb, &route, cancel).await?;
        // Decided per request: the policy of this provider, and how full the context is right now.
        let limit = if resp.status().is_success() {
            Duration::ZERO
        } else {
            self.cfg().mu.retry.policy(&req.model.provider).limit(retry::context_fill(req))
        };
        let resp = check_status(resp, &route, self.store.path(), rekeyed, limit, cancel, failover).await?;
        ev(StreamEvent::Headers { status: resp.status().as_u16() });
        let result = pump_sse(resp, format.decoder(req, dump), &route, cancel, ev).await;
        match result {
            Err(ProviderError::RateLimit { msg, retry_after }) if !failover => {
                Err(ProviderError::Retryable { msg, retry_after })
            }
            result => result,
        }
    }

    /// The POST for `body`: the wire's URL and headers, then the route's auth.
    fn build(
        &self,
        req: &Request<'_>,
        route: &Route,
        format: &dyn WireFormat,
        body: String,
    ) -> Result<reqwest::RequestBuilder, ProviderError> {
        let client = self.client().map_err(|e| ProviderError::Fatal(format!("cannot build the HTTP client: {e}")))?;
        let mut rb = client.post(format.url(&route.base)).header("content-type", "application/json");
        for (k, v) in format.headers(req) {
            rb = rb.header(k, v);
        }
        route.auth.apply(rb.body(body))
    }
}

/// Whether retrying a failed request can repeat output the caller already saw.
#[derive(Clone, Copy)]
pub(crate) enum Replay {
    Once,
    Free,
    Watched { next_model: bool },
}

/// Identifies requests with matching cache inputs across processes of the same build.
fn head_key(req: &Request<'_>) -> String {
    let mut h = std::hash::DefaultHasher::new();
    let head = req.system.split(SYSTEM_DYNAMIC_BOUNDARY).next();
    (&req.model.id, head, req.thinking.get().as_str()).hash(&mut h);
    for t in req.tools {
        (&t.name, &t.description, t.schema.to_string()).hash(&mut h);
    }
    format!("{:016x}", h.finish())
}

/// A ChatGPT sign-in that could not be refreshed: a transient failure is retried, anything else is shown.
fn route_error(e: anyhow::Error) -> ProviderError {
    match e.downcast_ref::<RefreshError>() {
        Some(RefreshError::Transient(_)) => ProviderError::Retryable { msg: e.to_string(), retry_after: None },
        _ => ProviderError::Fatal(e.to_string()),
    }
}

/// Sends `rb`, or gives up when `cancel` fires. A failed connect is retried and names the peer; a
/// request that could not be built (a malformed URL) never succeeds, so it is not retried.
async fn send(
    rb: reqwest::RequestBuilder,
    route: &Route,
    cancel: &CancellationToken,
) -> Result<reqwest::Response, ProviderError> {
    tokio::select! {
        r = rb.send() => r.map_err(|e| {
            if e.is_builder() {
                ProviderError::Fatal(format!("bad request to {}: {e}", route.peer()))
            } else {
                ProviderError::Retryable { msg: format!("cannot reach {}: {e}", route.peer()), retry_after: None }
            }
        }),
        _ = cancel.cancelled() => Err(ProviderError::Aborted),
    }
}

/// The response of a success status. An error status becomes the error to return or retry; a
/// 401 from a `!command` key runs the command once more (`rekeyed` records that it did).
async fn check_status(
    resp: reqwest::Response,
    route: &Route,
    store: &std::path::Path,
    rekeyed: &mut bool,
    wait_limit: Duration,
    cancel: &CancellationToken,
    failover: bool,
) -> Result<reqwest::Response, ProviderError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let (retry_after, should_retry) = retry::headers(resp.headers());
    if !(failover && status.as_u16() == 429)
        && let Some(e) = retry::too_long(retry_after, wait_limit)
    {
        return Err(e);
    }
    let request_id = resp.headers().get("x-request-id").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let body = tokio::select! {
        r = tokio::time::timeout(STREAM_IDLE, resp.text()) => r.ok().and_then(Result::ok).unwrap_or_default(),
        _ = cancel.cancelled() => return Err(ProviderError::Aborted),
    };
    let text = mu_base::secrets::redact_keys(&body);
    // Neither is waited out, and `x-should-retry: false` must not stop the next model being tried.
    if failover
        && (status.as_u16() == 429 && route.def.is_some() && should_retry == Some(false)
            || retry::spent_credit(status.as_u16(), &text))
    {
        return Err(ProviderError::RateLimit { msg: format!("HTTP {status}: {text}"), retry_after: None });
    }
    if let Some(DirectProvider::Builtin(def)) = &route.def
        && def.kind == Credential::ChatgptPlan
    {
        // One forced refresh per stream: a second rejection of a fresh token means the sign-in is no good.
        if status.as_u16() == 401 && !*rekeyed {
            *rekeyed = true;
            return Err(ProviderError::Retryable {
                msg: format!("{} rejected the sign-in; refreshing it", def.label),
                retry_after: Some(Duration::ZERO),
            });
        }
        let e = retry::chatgpt_error(status.as_u16(), retry_after, &text, request_id.as_deref());
        if failover && status.as_u16() == 429 {
            return Err(retry::honour_should_retry(
                ProviderError::RateLimit { msg: e.to_string(), retry_after },
                should_retry,
            ));
        }
        let e = match e {
            ProviderError::RateLimit { msg, retry_after } => ProviderError::Retryable { msg, retry_after },
            e => e,
        };
        return Err(retry::honour_should_retry(e, should_retry));
    }
    if let Some(def) = &route.def
        && status.as_u16() == 401
        && !*rekeyed
        && crate::auth::store::forget_cached(store, def.id())
    {
        *rekeyed = true;
        return Err(ProviderError::Retryable {
            msg: format!("{} rejected the API key; running its command again", def.label()),
            retry_after: Some(Duration::ZERO),
        });
    }
    let e = retry::http_error(status.as_u16(), retry_after, should_retry, &text, route.def.as_ref().map(|d| d.label()));
    if !failover && let ProviderError::RateLimit { msg, retry_after } = e {
        return Err(retry::honour_should_retry(
            ProviderError::Retryable { msg, retry_after },
            if route.def.is_some() { should_retry } else { None },
        ));
    }
    Err(e)
}

/// Feeds the response's bytes to `dec` until it completes the message. Silence for `STREAM_IDLE`
/// or a cancel ends the turn. A failed attempt reports the usage it was billed for first.
async fn pump_sse(
    resp: reqwest::Response,
    mut dec: Box<dyn Decoder>,
    route: &Route,
    cancel: &CancellationToken,
    ev: &mut dyn FnMut(StreamEvent),
) -> Result<Message, ProviderError> {
    let r = pump(resp, dec.as_mut(), route, cancel, ev).await;
    if r.is_err() {
        let u = dec.usage();
        if u.input + u.output + u.cache_read + u.cache_write > 0 {
            ev(StreamEvent::FailedAttemptUsage(u));
        }
    }
    r
}

async fn pump(
    resp: reqwest::Response,
    dec: &mut dyn Decoder,
    route: &Route,
    cancel: &CancellationToken,
    ev: &mut dyn FnMut(StreamEvent),
) -> Result<Message, ProviderError> {
    let mut bytes = resp.bytes_stream();
    let mut reported = None::<tokio::time::Instant>;
    loop {
        let chunk = tokio::select! {
            c = tokio::time::timeout(STREAM_IDLE, bytes.next()) => match c {
                Ok(c) => c,
                Err(_) => {
                    return Err(ProviderError::Retryable {
                        msg: format!("no data from {} for {}s", route.idle_peer(), STREAM_IDLE.as_secs()),
                        retry_after: None,
                    });
                }
            },
            _ = cancel.cancelled() => return Err(ProviderError::Aborted),
        };
        match chunk {
            Some(Ok(c)) => {
                let mut emitted = false;
                let mut seen = |e: StreamEvent| {
                    emitted = true;
                    ev(e);
                };
                if let Some(msg) = dec.feed(&c, &mut seen)? {
                    return Ok(msg);
                }
                if dec.saw_data() && !emitted && reported.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                    reported = Some(tokio::time::Instant::now());
                    ev(StreamEvent::Progress);
                }
            }
            Some(Err(e)) => {
                return Err(ProviderError::Retryable { msg: format!("stream error: {e}"), retry_after: None });
            }
            None => {
                if let Some(msg) = dec.finish() {
                    return Ok(msg);
                }
                return Err(ProviderError::Retryable { msg: "stream ended early".into(), retry_after: None });
            }
        }
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;
    use mu_base::models::{Api, same_origin};

    #[test]
    fn api_strings_are_omps_and_sessions_stay_replayable() {
        for a in [Api::AnthropicMessages, Api::OpenAiResponses, Api::OpenAiCompletions] {
            assert_eq!(Api::parse(a.as_str()), Some(a));
        }
        assert_eq!(Api::parse("anthropic-messages"), Some(Api::AnthropicMessages));
        assert_eq!(Api::parse("google-gemini"), None);
        // A message an omp-written (or earlier mu) session stores replays to the same provider only.
        let m = ModelSpec::gateway("anthropic/claude-sonnet-5-5", 1, 1);
        assert!(same_origin("anthropic-messages", "anthropic", &m));
        assert!(!same_origin("anthropic-messages", "openai", &m));
        assert!(!same_origin("openai-responses", "anthropic", &m));
    }

    #[test]
    fn peers_are_named_by_route() {
        let gw = Route { base: "http://127.0.0.1:9".into(), auth: Auth::Bearer("t".into()), def: None };
        assert_eq!(gw.peer(), "gateway at http://127.0.0.1:9");
        assert_eq!(gw.idle_peer(), "the gateway");
        let n = Route {
            base: "https://api.anthropic.com/v1".into(),
            auth: Auth::XApiKey("k".into()),
            def: native_def("anthropic").map(DirectProvider::Builtin),
        };
        assert_eq!((n.peer().as_str(), n.idle_peer().as_str()), ("api.anthropic.com", "api.anthropic.com"));
    }
}

#[cfg(test)]
mod chatgpt_route_tests {
    use super::*;
    use crate::auth::chatgpt::{Account, DIRECT_SCOPE, Tokens};
    use crate::auth::store::Store;
    use mu_testutil::{Reply, block_on, fake_server};
    use std::path::PathBuf;

    const SSE: &str = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"delta\":\"pong\"}\n\n\
        event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":3,\"output_tokens\":1}}}\n\n";
    const ACCESS: &str = "acc-route-0123456789";
    const FRESH: &str = "acc-fresh-0123456789";

    fn ok() -> Reply {
        Reply::new(200, SSE).header("content-type", "text/event-stream")
    }

    fn refresh_reply() -> Reply {
        let body = format!(
            r#"{{"access_token":"{FRESH}","refresh_token":"ref-fresh-0123456789","token_type":"Bearer","expires_in":3600}}"#
        );
        Reply::new(200, &body).header("content-type", "application/json")
    }

    /// Providers over a private store signed in to the plan, with the issuer and the API at the fake servers.
    /// The token is not due, so only a forced refresh reaches the issuer.
    fn plan(auth: &str, api: &str) -> (Providers, PathBuf) {
        let d = std::env::temp_dir().join(format!("mu-chatgpt-route-{}", uuid::Uuid::new_v4()));
        let store = Store::at(d.join("auth.json"));
        store
            .update_chatgpt(|c| {
                c.auth_base = Some(auth.into());
                c.api_base = Some(api.into());
                true
            })
            .unwrap();
        let account = Account {
            client_id: "oaiapp_route".into(),
            subject: "route-subject".into(),
            email: None,
            tokens: Some(Tokens {
                id_token: "id-route-0123456789".into(),
                access_token: ACCESS.into(),
                refresh_token: "ref-route-0123456789".into(),
                refresh_at: i64::MAX / 2,
                scopes: vec![DIRECT_SCOPE.into()],
            }),
            added: "2026-11-06T00:00:00Z".into(),
        };
        store.chatgpt_save(account).unwrap();
        (Providers::with_store(Rc::new(Configs::default()), no_gateway(), store), d)
    }

    async fn turn(p: &Providers, events: &mut Vec<String>) -> Result<Message, ProviderError> {
        let (spec, _) = p.resolve("openai-chatgpt/gpt-5.5").unwrap();
        let msgs = [Message::user("ping")];
        let req = Request {
            model: &spec,
            thinking: Rc::new(Cell::new(Thinking::Off)),
            system: "be brief",
            tools: &[],
            messages: &msgs,
            max_tokens: Some(4096),
            session_id: Some("s1"),
        };
        let mut ev = |e: StreamEvent| {
            events.push(match e {
                StreamEvent::Text(t) => format!("text:{t}"),
                StreamEvent::Retry { reason, .. } => format!("retry:{reason}"),
                StreamEvent::Headers { status } => format!("headers:{status}"),
                StreamEvent::Progress => return,
                _ => "other".into(),
            })
        };
        p.stream(&req, &CancellationToken::new(), &mut ev).await
    }

    #[test]
    fn failover_rate_limits_respect_the_per_call_threshold() {
        block_on(async {
            for (delay, expected) in [(None, None), (Some("31000"), Some(Duration::from_secs(31)))] {
                let mut reply = Reply::new(429, "slow down");
                if let Some(ms) = delay {
                    reply = reply.header("retry-after-ms", ms);
                }
                let (api, seen) = fake_server(vec![reply]).await;
                let (auth, _) = fake_server(vec![refresh_reply()]).await;
                let (p, d) = plan(&auth, &api);
                let (spec, _) = p.resolve("openai-chatgpt/gpt-5.5").unwrap();
                let msgs = [Message::user("ping")];
                let req = Request {
                    model: &spec,
                    thinking: Rc::new(Cell::new(Thinking::Off)),
                    system: "",
                    tools: &[],
                    messages: &msgs,
                    max_tokens: None,
                    session_id: None,
                };
                let result = p
                    .stream_with_rate_limit(&req, &CancellationToken::new(), &mut |_| {}, Duration::from_secs(30), true)
                    .await;
                assert!(matches!(result, Err(ProviderError::RateLimit { retry_after, .. }) if retry_after == expected));
                assert_eq!(seen.lock().unwrap().len(), 1);
                let _ = std::fs::remove_dir_all(d);
            }
        });
    }

    #[test]
    fn failover_honours_native_do_not_retry_and_short_wait_policy() {
        block_on(async {
            for (header, max_wait) in [(Some("false"), None), (None, Some("1s"))] {
                let mut reply = Reply::new(429, "slow down").header("retry-after-ms", "2000");
                if let Some(value) = header {
                    reply = reply.header("x-should-retry", value);
                }
                let (api, seen) = fake_server(vec![reply]).await;
                let (auth, _) = fake_server(vec![refresh_reply()]).await;
                let (p, d) = plan(&auth, &api);
                if let Some(wait) = max_wait {
                    let mut c = Configs::default();
                    c.mu.retry.max_wait = Some(wait.into());
                    p.set_cfg(Rc::new(c));
                }
                let (spec, _) = p.resolve("openai-chatgpt/gpt-5.5").unwrap();
                let msgs = [Message::user("ping")];
                let req = Request {
                    model: &spec,
                    thinking: Rc::new(Cell::new(Thinking::Off)),
                    system: "",
                    tools: &[],
                    messages: &msgs,
                    max_tokens: None,
                    session_id: None,
                };
                let result = p
                    .stream_with_rate_limit(&req, &CancellationToken::new(), &mut |_| {}, Duration::from_secs(30), true)
                    .await;
                assert!(matches!(result, Err(ProviderError::RateLimit { .. })), "{result:?}");
                assert_eq!(seen.lock().unwrap().len(), 1);
                let _ = std::fs::remove_dir_all(d);
            }
        });
    }

    #[test]
    fn failover_rate_limit_retries_short_waits() {
        block_on(async {
            let (api, seen) = fake_server(vec![Reply::new(429, "slow down").header("retry-after-ms", "0"), ok()]).await;
            let (auth, _) = fake_server(vec![refresh_reply()]).await;
            let (p, d) = plan(&auth, &api);
            let (spec, _) = p.resolve("openai-chatgpt/gpt-5.5").unwrap();
            let msgs = [Message::user("ping")];
            let req = Request {
                model: &spec,
                thinking: Rc::new(Cell::new(Thinking::Off)),
                system: "",
                tools: &[],
                messages: &msgs,
                max_tokens: None,
                session_id: None,
            };
            assert!(
                p.stream_with_rate_limit(&req, &CancellationToken::new(), &mut |_| {}, Duration::from_secs(30), true)
                    .await
                    .is_ok()
            );
            assert_eq!(seen.lock().unwrap().len(), 2);
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_plan_request_is_bearer_and_omits_the_fields_the_plan_refuses() {
        block_on(async {
            let (api, seen) = fake_server(vec![ok()]).await;
            let (auth, hits) = fake_server(vec![refresh_reply()]).await;
            let (p, d) = plan(&auth, &api);
            let mut events = Vec::new();
            let m = turn(&p, &mut events).await.unwrap();
            let Message::Assistant { provider, api: wire, .. } = &m else { panic!() };
            assert_eq!((provider.as_str(), wire.as_str()), ("openai-chatgpt", "openai-responses"));
            assert_eq!(events, ["headers:200", "text:pong"]);
            let raw = seen.lock().unwrap()[0].clone();
            let head = raw.split("\r\n\r\n").next().unwrap().to_lowercase();
            assert!(head.starts_with("post /responses "), "{head}");
            assert!(head.contains(&format!("authorization: bearer {ACCESS}")), "{head}");
            assert!(head.contains("session_id: s1\r\n"), "{head}");
            let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!((&body["store"], &body["stream"]), (&json!(false), &json!(true)));
            assert!(body.get("instructions").is_none());
            assert_eq!(
                body["input"][0],
                json!({"role":"developer","content":[{"type":"input_text","text":"be brief"}]})
            );
            for field in ["max_output_tokens", "temperature", "top_p", "truncation", "user", "metadata"] {
                assert!(body.get(field).is_none(), "{field}");
            }
            assert!(hits.lock().unwrap().is_empty(), "a token that is not due is not refreshed");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_side_request_takes_the_parent_sessions_cache_route() {
        block_on(async {
            let (api, seen) = fake_server(vec![ok(), ok(), ok(), ok()]).await;
            let (auth, _) = fake_server(vec![refresh_reply()]).await;
            let (p, d) = plan(&auth, &api);
            let cancel = CancellationToken::new();
            for parent in [Some("parent-1"), None] {
                let out = p.complete("openai-chatgpt/gpt-5.5", "title it", "ping", 64, parent, &cancel).await.unwrap();
                assert_eq!(out, "pong");
            }
            p.set_cfg(Rc::new(Configs {
                mu: toml::from_str("[providers]\ncache_retention = 'none'\n").unwrap(),
                ..Default::default()
            }));
            for _ in 0..2 {
                p.complete("openai-chatgpt/gpt-5.5", "title it", "ping", 64, Some("parent-1"), &cancel).await.unwrap();
            }
            let requests = seen.lock().unwrap();
            let sessions: Vec<_> = requests
                .iter()
                .map(|raw| {
                    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
                    let sid = head.lines().find_map(|line| line.strip_prefix("session_id: "));
                    let body: Value = serde_json::from_str(body).unwrap();
                    (sid, body.get("prompt_cache_key").cloned())
                })
                .collect();
            assert_eq!(sessions[0], (Some("parent-1"), Some(json!("parent-1"))));
            assert_eq!(sessions[1], (None, None));
            for (id, key) in &sessions[2..] {
                assert!(uuid::Uuid::parse_str(id.unwrap()).is_ok());
                assert!(key.is_none());
            }
            assert_ne!(sessions[2].0, sessions[3].0, "uncached side calls get separate routes");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_401_refreshes_the_token_once_and_retries() {
        block_on(async {
            let (api, seen) = fake_server(vec![Reply::new(401, r#"{"detail":"no"}"#), ok()]).await;
            let (auth, hits) = fake_server(vec![refresh_reply()]).await;
            let (p, d) = plan(&auth, &api);
            let mut events = Vec::new();
            turn(&p, &mut events).await.unwrap();
            let reqs = seen.lock().unwrap().clone();
            assert_eq!(reqs.len(), 2);
            assert!(reqs[0].to_lowercase().contains(&format!("authorization: bearer {ACCESS}")), "{}", reqs[0]);
            assert!(reqs[1].to_lowercase().contains(&format!("authorization: bearer {FRESH}")), "{}", reqs[1]);
            assert_eq!(hits.lock().unwrap().len(), 1, "one refresh");
            assert!(events.iter().any(|e| e.starts_with("retry:")), "{events:?}");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_second_401_says_to_sign_in_again() {
        block_on(async {
            let (api, seen) = fake_server(vec![Reply::new(401, r#"{"detail":"no"}"#)]).await;
            let (auth, hits) = fake_server(vec![refresh_reply()]).await;
            let (p, d) = plan(&auth, &api);
            let e = turn(&p, &mut Vec::new()).await.unwrap_err();
            let msg = e.to_string();
            assert!(matches!(e, ProviderError::Fatal(_)) && msg.contains("run /login"), "{msg}");
            assert!(!msg.contains("API key"), "{msg}");
            assert_eq!(seen.lock().unwrap().len(), 2, "one retry, then the error");
            assert_eq!(hits.lock().unwrap().len(), 1);
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_usage_limit_is_fatal_and_names_the_usage_page() {
        block_on(async {
            let body = r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded","message":"limit reached"}}"#;
            let (api, seen) = fake_server(vec![Reply::new(429, body)]).await;
            let (auth, _) = fake_server(vec![refresh_reply()]).await;
            let (p, d) = plan(&auth, &api);
            let e = turn(&p, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(e, ProviderError::Fatal(_)) && e.to_string().contains(chatgpt::USAGE_URL), "{e}");
            assert_eq!(seen.lock().unwrap().len(), 1, "never retried");
            let _ = std::fs::remove_dir_all(d);
        });
    }
}

#[cfg(test)]
mod native_route_tests {
    use super::*;
    use crate::auth::store::{Entry, Store};
    use mu_base::config::{MuConfig, MuRetry, RetryRule};
    use mu_base::tool::ToolDef;
    use mu_testutil::block_on as rt;
    use mu_testutil::{Reply, fake_server};
    use std::path::PathBuf;

    const SSE: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\"}}\n\n\
        event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
        event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"pong\"}}\n\n\
        event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
        event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"cache_read_input_tokens\":4}}\n\n\
        event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    fn ok() -> Reply {
        Reply::new(200, SSE).header("content-type", "text/event-stream")
    }

    #[test]
    fn openrouter_side_requests_share_the_gateway_route_unless_isolated() {
        rt(async {
            let (base, seen) = fake_server(vec![ok(), ok(), ok()]).await;
            let gateway = endpoint::GatewaySource::new(endpoint::start_fn(move || {
                let base = base.clone();
                async move { Ok((base, "test-token".into())) }
            }));
            let p = Providers::for_tests(Rc::new(Configs::default()), gateway);
            p.gw_fresh.set(true);
            let sel = "openrouter/openai/gpt-5.5";
            let (model, _) = p.resolve(sel).unwrap();
            let msgs = [Message::user("ping")];
            let req = Request {
                model: &model,
                thinking: Rc::new(Cell::new(Thinking::Off)),
                system: "be brief",
                tools: &[],
                messages: &msgs,
                max_tokens: None,
                session_id: Some("parent-1"),
            };
            let cancel = CancellationToken::new();
            p.stream(&req, &cancel, &mut |_| {}).await.unwrap();
            p.complete(sel, "title it", "ping", 64, req.session_id, &cancel).await.unwrap();
            let mut cfg = Configs::default();
            cfg.mu.providers.cache_retention = CacheRetention::None;
            p.set_cfg(Rc::new(cfg));
            p.complete(sel, "title it", "ping", 64, req.session_id, &cancel).await.unwrap();

            let requests = seen.lock().unwrap();
            let sessions: Vec<_> = requests
                .iter()
                .map(|raw| {
                    let (head, _) = raw.split_once("\r\n\r\n").unwrap();
                    assert!(head.starts_with("POST /v1/messages "), "{head}");
                    head.lines().find_map(|line| line.strip_prefix("x-session-id: ")).unwrap()
                })
                .collect();
            assert_eq!(sessions[..2], ["parent-1", "parent-1"]);
            assert!(uuid::Uuid::parse_str(sessions[2]).is_ok());
        });
    }

    /// Providers over a private store whose `anthropic` entry points at `base`, with no gateway.
    fn providers(entry: Entry) -> (Providers, PathBuf) {
        let d = std::env::temp_dir().join(format!("mu-route-{}", uuid::Uuid::new_v4()));
        let store = Store::at(d.join("auth.json"));
        store.set("anthropic", entry).unwrap();
        let p = Providers::with_store(Rc::new(Configs::default()), no_gateway(), store);
        (p, d)
    }

    fn entry(key: &str, base: &str) -> Entry {
        Entry { base_url: Some(base.into()), ..Entry::literal(key) }
    }

    async fn turn(p: &Providers, level: Thinking, events: &mut Vec<String>) -> Result<Message, ProviderError> {
        let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
        assert!(spec.native, "a stored key routes the provider natively");
        let tools = [ToolDef { name: "t".into(), description: "d".into(), schema: json!({"type":"object"}) }];
        let msgs = [Message::user("ping")];
        let req = Request {
            model: &spec,
            thinking: Rc::new(Cell::new(level)),
            system: "be brief",
            tools: &tools,
            messages: &msgs,
            max_tokens: Some(4096),
            session_id: Some("s1"),
        };
        let mut ev = |e: StreamEvent| {
            events.push(match e {
                StreamEvent::Text(t) => format!("text:{t}"),
                StreamEvent::Retry { delay, reason, .. } => format!("retry:{}ms:{reason}", delay.as_millis()),
                StreamEvent::Headers { status } => format!("headers:{status}"),
                StreamEvent::Progress => return,
                _ => "other".into(),
            })
        };
        p.stream(&req, &CancellationToken::new(), &mut ev).await
    }

    fn body_of(raw: &str) -> Value {
        serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }

    #[test]
    fn a_refused_request_is_saved_without_secrets_only_when_asked() {
        const REFUSED: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_dump\"}}\n\n\
            event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n\
            event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"weighing it\"}}\n\n\
            event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
            event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\",\"stop_details\":{\"category\":\"reasoning_extraction\"}},\"usage\":{\"output_tokens\":3}}\n\n\
            event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let secret = format!("sk-ant-api03-{}", "a1B2c3D4".repeat(10));
        let credential = "opaque-test-credential";
        let prompt = format!("refusal-dump-test {secret} {credential}");
        let dumps = || -> Vec<(PathBuf, String)> {
            let dir = mu_testutil::home().join("logs").join("refusals");
            let Ok(files) = std::fs::read_dir(dir) else { return Vec::new() };
            files
                .flatten()
                .filter_map(|f| {
                    let content = std::fs::read_to_string(f.path()).ok()?;
                    content.contains("refusal-dump-test").then(|| (f.path(), content))
                })
                .collect()
        };
        rt(async {
            mu_testutil::home();
            for enabled in [false, true] {
                let reply = Reply::new(200, REFUSED).header("content-type", "text/event-stream");
                let (url, _) = fake_server(vec![reply]).await;
                let (p, d) = providers(entry(credential, &url));
                let mut cfg = Configs::default();
                if enabled {
                    cfg.mu.providers.anthropic = toml::from_str("dump_refusals = true").unwrap();
                }
                p.set_cfg(Rc::new(cfg));
                let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
                let msgs = [Message::user(&prompt)];
                let req = Request {
                    model: &spec,
                    thinking: Rc::new(Cell::new(Thinking::High)),
                    system: "s",
                    tools: &[],
                    messages: &msgs,
                    max_tokens: None,
                    session_id: None,
                };
                let reply = p.stream(&req, &CancellationToken::new(), &mut |_| {}).await;
                assert!(matches!(reply, Err(ProviderError::ReasoningRefusal)), "{reply:?}");
                let saved = dumps();
                assert_eq!(saved.len(), usize::from(enabled));
                if let Some((path, dump)) = saved.first() {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
                    assert!(!dump.contains(&secret) && !dump.contains(credential), "{dump}");
                    let v: Value = serde_json::from_str(dump).unwrap();
                    assert_eq!(v["reply"]["content"][0]["thinking"], "weighing it");
                    let events: Vec<_> = v["events"].as_array().unwrap().iter().map(|e| e["event"].clone()).collect();
                    assert_eq!(
                        events,
                        [
                            "message_start",
                            "content_block_start",
                            "content_block_delta",
                            "content_block_stop",
                            "message_delta",
                            "message_stop"
                        ]
                        .map(|s| json!(s))
                    );
                    assert_eq!(v["events"][4]["category"], "reasoning_extraction");
                    assert_eq!(v["events"][4]["output_tokens"], 3);
                    assert!(v.get("headers").is_none());
                    std::fs::remove_file(path).unwrap();
                }
                let _ = std::fs::remove_dir_all(d);
            }
        });
    }

    #[test]
    fn a_native_request_carries_the_key_and_betas_and_no_authorization() {
        rt(async {
            let (base, seen) = fake_server(vec![ok()]).await;
            let (p, d) = providers(entry("sk-ant-api03-NATIVE0123456789", &base));
            let mut events = Vec::new();
            let m = turn(&p, Thinking::High, &mut events).await.unwrap();
            let Message::Assistant { content, api, provider, usage, .. } = &m else { panic!() };
            assert_eq!((api.as_str(), provider.as_str()), ("anthropic-messages", "anthropic"));
            assert!(matches!(&content[0], Block::Text { text } if text == "pong"));
            assert_eq!((usage.input, usage.cache_read), (10, 4));
            assert_eq!(events, ["headers:200", "text:pong"]);

            let raw = seen.lock().unwrap()[0].clone();
            let head = raw.split("\r\n\r\n").next().unwrap().to_lowercase();
            assert!(head.starts_with("post /v1/messages "), "{head}");
            assert!(head.contains("x-api-key: sk-ant-api03-native0123456789"), "{head}");
            assert!(head.contains("anthropic-version: 2023-06-01"), "{head}");
            assert!(!head.contains("authorization"), "{head}");
            let beta = head.lines().find(|l| l.starts_with("anthropic-beta:")).unwrap();
            for b in ["effort-2025-11-24", "context-management-2025-06-27", "fine-grained-tool-streaming-2025-05-14"] {
                assert!(beta.contains(b), "{beta}");
            }
            let body = body_of(&raw);
            assert_eq!(body["model"], "claude-sonnet-5-5");
            assert_eq!(body["thinking"]["type"], "adaptive");
            assert_eq!(body["output_config"]["effort"], "high");
            assert_eq!(body.to_string().matches("cache_control").count(), 3, "last tool, system, last message");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_rejected_key_says_so_and_is_not_echoed() {
        rt(async {
            let (base, seen) =
                fake_server(vec![Reply::new(401, r#"{"error":"invalid x-api-key sk-ant-api03-NATIVE0123456789"}"#)])
                    .await;
            let (p, d) = providers(entry("sk-ant-api03-NATIVE0123456789", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(e, ProviderError::Fatal(_)), "{e:?}");
            let msg = e.to_string();
            assert!(msg.contains("Anthropic rejected the API key; run /login to replace it"), "{msg}");
            assert!(!msg.contains("NATIVE0123456789") && !msg.contains("gateway"), "{msg}");
            assert_eq!(seen.lock().unwrap().len(), 1, "a stored key is not retried");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_command_key_is_run_again_once_after_a_401() {
        rt(async {
            let d0 = std::env::temp_dir().join(format!("mu-rekey-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&d0).unwrap();
            let counter = d0.join("n");
            let cmd = format!(
                "!n=$(cat {c} 2>/dev/null || echo 0); echo $((n+1)) > {c}; echo rotating-key-$n",
                c = counter.display()
            );
            let (base, seen) = fake_server(vec![Reply::new(401, "stale"), ok()]).await;
            let (p, d) = providers(Entry { base_url: Some(base.clone()), ..Entry::reference(&cmd).unwrap() });
            let mut events = Vec::new();
            turn(&p, Thinking::Off, &mut events).await.unwrap();
            let reqs = seen.lock().unwrap().clone();
            assert_eq!(reqs.len(), 2);
            assert!(reqs[0].to_lowercase().contains("x-api-key: rotating-key-0"), "{}", reqs[0]);
            assert!(reqs[1].to_lowercase().contains("x-api-key: rotating-key-1"), "{}", reqs[1]);
            assert!(events.iter().any(|e| e.starts_with("retry:0ms")), "{events:?}");

            // Rejected again: one re-run only, then the error.
            let (base, seen) = fake_server(vec![Reply::new(401, "stale")]).await;
            let (p, d2) = providers(Entry {
                base_url: Some(base),
                ..Entry::reference(&cmd.replace("echo rotating", "echo again")).unwrap()
            });
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(e.to_string().contains("rejected the API key"), "{e}");
            assert_eq!(seen.lock().unwrap().len(), 2);
            for x in [d, d2, d0] {
                let _ = std::fs::remove_dir_all(x);
            }
        });
    }

    #[test]
    fn retry_after_ms_and_x_should_retry_are_honoured() {
        rt(async {
            let (base, seen) =
                fake_server(vec![Reply::new(429, "slow down").header("retry-after-ms", "7"), ok()]).await;
            let (p, d) = providers(entry("sk-ant-api03-NATIVE0123456789", &base));
            let mut events = Vec::new();
            turn(&p, Thinking::Off, &mut events).await.unwrap();
            assert_eq!(seen.lock().unwrap().len(), 2);
            assert!(events[0].starts_with("retry:7ms:"), "{events:?}");

            let (base, seen) = fake_server(vec![Reply::new(529, "overloaded").header("x-should-retry", "false")]).await;
            let (p, d2) = providers(entry("sk-ant-api03-NATIVE0123456789", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(e, ProviderError::Fatal(_)), "{e:?}");
            assert_eq!(seen.lock().unwrap().len(), 1);
            for x in [d, d2] {
                let _ = std::fs::remove_dir_all(x);
            }
        });
    }

    #[test]
    fn spent_credit_is_a_usage_limit_only_when_there_is_a_model_to_fail_over_to() {
        rt(async {
            let reply = || {
                let body = r#"{"type":"error","error":{"type":"invalid_request_error","message":"Your credit balance is too low to access the Anthropic API."}}"#;
                Reply::new(400, body).header("x-should-retry", "false")
            };
            let (base, seen) = fake_server(vec![reply()]).await;
            let (p, d) = providers(entry("test-key", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(e, ProviderError::Fatal(_)), "{e:?}");
            assert_eq!(seen.lock().unwrap().len(), 1);

            let (base, seen) = fake_server(vec![reply()]).await;
            let (p, d2) = providers(entry("test-key", &base));
            let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
            let msgs = [Message::user("ping")];
            let req = Request {
                model: &spec,
                thinking: Rc::new(Cell::new(Thinking::Off)),
                system: "",
                tools: &[],
                messages: &msgs,
                max_tokens: Some(100),
                session_id: None,
            };
            let e = p
                .stream_with_rate_limit(&req, &CancellationToken::new(), &mut |_| {}, Duration::from_secs(30), true)
                .await
                .unwrap_err();
            assert!(matches!(e, ProviderError::RateLimit { .. }), "{e:?}");
            assert_eq!(seen.lock().unwrap().len(), 1);
            for x in [d, d2] {
                let _ = std::fs::remove_dir_all(x);
            }
        });
    }

    #[test]
    fn a_relayed_usage_policy_refusal_is_not_retried() {
        rt(async {
            let body = r#"{"error":{"message":"Your prompt was flagged as potentially violating our usage policy."}}"#;
            let (base, seen) = fake_server(vec![Reply::new(503, body), ok()]).await;
            let (p, d) = providers(entry("test-key", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(e, ProviderError::Fatal(_)), "{e:?}");
            assert_eq!(seen.lock().unwrap().len(), 1);
            let _ = std::fs::remove_dir_all(d);
        });
    }

    /// A stream that sends `deltas` and is then cut by the relay.
    fn cut(deltas: &[Value]) -> Reply {
        let start = json!({"type":"message_start","message":{"id":"m","usage":{"input_tokens":1}}});
        let drop = json!({"type":"error","error":{"type":"upstream_stream_truncated","message":"cut"}});
        let body: String = std::iter::once(&start)
            .chain(deltas)
            .chain([&drop])
            .map(|d| format!("event: {}\ndata: {d}\n\n", d["type"].as_str().unwrap()))
            .collect();
        Reply::new(200, &body).header("content-type", "text/event-stream")
    }

    fn block(kind: &str, delta: Value) -> Vec<Value> {
        vec![
            json!({"type":"content_block_start","index":0,"content_block":{"type":kind,"id":"t","name":"read","thinking":"","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":delta}),
        ]
    }

    /// Runs one request against `replies`, under a chain with a next model or not; the error and
    /// how many requests were made.
    async fn cut_stream(replies: Vec<Reply>, next_model: bool) -> (Result<Message, ProviderError>, usize) {
        let (base, seen) = fake_server(replies).await;
        let (p, d) = providers(entry("test-key", &base));
        let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
        let msgs = [Message::user("ping")];
        let req = Request {
            model: &spec,
            thinking: Rc::new(Cell::new(Thinking::Off)),
            system: "",
            tools: &[],
            messages: &msgs,
            max_tokens: Some(100),
            session_id: None,
        };
        let cancel = CancellationToken::new();
        let r = if next_model {
            p.stream_with_rate_limit(&req, &cancel, &mut |_| {}, Duration::from_secs(30), true).await
        } else {
            p.stream(&req, &cancel, &mut |_| {}).await
        };
        let _ = std::fs::remove_dir_all(d);
        let requests = seen.lock().unwrap().len();
        (r, requests)
    }

    #[test]
    fn a_cut_after_reasoning_gets_one_more_try_and_then_the_next_model() {
        rt(async {
            let thought = || cut(&block("thinking", json!({"type":"thinking_delta","thinking":"hm"})));
            let (r, requests) = cut_stream(vec![thought(), thought(), ok()], true).await;
            assert!(matches!(r, Err(ProviderError::Dropped(_))), "{r:?}");
            assert_eq!(requests, 2);
            // Nothing streamed: another route may do better at once.
            let (r, requests) = cut_stream(vec![cut(&[]), ok()], true).await;
            assert!(matches!(r, Err(ProviderError::Dropped(_))), "{r:?}");
            assert_eq!(requests, 1);
            // With no model to move to, the retry budget applies.
            let (r, requests) = cut_stream(vec![thought(), thought(), ok()], false).await;
            assert!(r.is_ok(), "{r:?}");
            assert_eq!(requests, 3);
        });
    }

    #[test]
    fn a_cut_after_visible_output_is_never_replayed() {
        rt(async {
            let text = block("text", json!({"type":"text_delta","text":"Hello"}));
            let call = block("tool_use", json!({"type":"input_json_delta","partial_json":"{\"pa"}));
            for (deltas, next_model) in [(&text, true), (&text, false), (&call, true), (&call, false)] {
                let (r, requests) = cut_stream(vec![cut(deltas), ok()], next_model).await;
                assert!(matches!(&r, Err(ProviderError::Fatal(m)) if m.contains("already shown")), "{r:?}");
                assert_eq!(requests, 1);
            }
        });
    }

    /// The gateway relays a provider's 429 as an in-stream error whose text ends in `retry-after-ms=N`.
    #[test]
    fn a_wait_in_an_error_event_is_honoured() {
        rt(async {
            let event = |ms: u32| {
                let data = json!({"type":"error","error":{"type":"rate_limit_error","message":format!("429 slow down retry-after-ms={ms}")}});
                Reply::new(200, &format!("event: error\ndata: {data}\n\n")).header("content-type", "text/event-stream")
            };
            let (base, seen) = fake_server(vec![event(7), ok()]).await;
            let (p, d) = providers(entry("test-key", &base));
            let mut events = Vec::new();
            turn(&p, Thinking::Off, &mut events).await.unwrap();
            assert_eq!(seen.lock().unwrap().len(), 2);
            assert!(
                matches!(events.as_slice(), [first, retry, second, text]
                    if first == "headers:200" && retry.starts_with("retry:7ms:") && second == "headers:200" && text == "text:pong"
                ),
                "{events:?}"
            );

            let (base, seen) = fake_server(vec![event(301_000)]).await;
            let (p, d2) = providers(entry("test-key", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(&e, ProviderError::Fatal(m) if m.contains("retry after 5m 1s")), "{e:?}");
            assert_eq!(seen.lock().unwrap().len(), 1);
            for x in [d, d2] {
                let _ = std::fs::remove_dir_all(x);
            }
        });
    }

    /// A 429 asking for an hour: refused under the default limit, waited out under a configured one.
    #[test]
    fn the_retry_config_decides_how_long_a_wait_is_worth_it() {
        rt(async {
            let reply = || Reply::new(429, "slow down").header("retry-after", "3600");
            let (base, seen) = fake_server(vec![reply()]).await;
            let (p, d) = providers(entry("test-key", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(matches!(&e, ProviderError::Fatal(m) if m.contains("retry after 1h")), "{e:?}");
            assert_eq!(seen.lock().unwrap().len(), 1);

            let own = RetryRule { max_wait: Some("2h".into()), context_below: None };
            let configs = [
                (
                    "a longer max_wait for the provider",
                    MuRetry { providers: [("anthropic".into(), own)].into(), ..Default::default() },
                ),
                ("a small context", MuRetry { context_below: Some(50.0), ..Default::default() }),
            ];
            for (toml, retry) in configs {
                let (base, _) = fake_server(vec![reply()]).await;
                let (p, d2) = providers(entry("test-key", &base));
                p.set_cfg(Rc::new(Configs { mu: MuConfig { retry, ..Default::default() }, ..Default::default() }));
                let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
                let msgs = [Message::user("ping")];
                let req = Request {
                    model: &spec,
                    thinking: Rc::new(Cell::new(Thinking::Off)),
                    system: "",
                    tools: &[],
                    messages: &msgs,
                    max_tokens: Some(100),
                    session_id: None,
                };
                let cancel = CancellationToken::new();
                let (c2, mut waits) = (cancel.clone(), Vec::new());
                let mut ev = |e: StreamEvent| {
                    if let StreamEvent::Retry { delay, .. } = e {
                        waits.push(delay);
                        c2.cancel();
                    }
                };
                let r = p.stream(&req, &cancel, &mut ev).await;
                assert!(matches!(r, Err(ProviderError::Aborted)), "{toml}: {r:?}");
                assert_eq!(waits, [Duration::from_secs(3600)], "{toml}");
                let _ = std::fs::remove_dir_all(d2);
            }
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn an_unreachable_host_is_named_not_called_the_gateway() {
        rt(async {
            let (p, d) = providers(entry("sk-ant-api03-NATIVE0123456789", "http://127.0.0.1:1"));
            let mut events = Vec::new();
            // Retries are quick: connection refused, five attempts at 2^n seconds would be slow, so
            // cancel after the first Retry event.
            let cancel = CancellationToken::new();
            let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
            let msgs = [Message::user("x")];
            let req = Request {
                model: &spec,
                thinking: Rc::new(Cell::new(Thinking::Off)),
                system: "",
                tools: &[],
                messages: &msgs,
                max_tokens: Some(100),
                session_id: None,
            };
            let c2 = cancel.clone();
            let mut ev = |e: StreamEvent| {
                if let StreamEvent::Retry { reason, .. } = e {
                    events.push(reason);
                    c2.cancel();
                }
            };
            let _ = p.stream(&req, &cancel, &mut ev).await;
            assert!(events[0].starts_with("cannot reach 127.0.0.1:1"), "{events:?}");
            assert!(!events[0].contains("gateway"), "{events:?}");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    /// A request that cannot be built (a malformed URL) fails at once: a retry cannot fix it.
    #[test]
    fn a_request_that_cannot_be_built_is_fatal() {
        let route = Route { base: "http://bad host".into(), auth: Auth::Bearer("t".into()), def: None };
        let rb = crate::net::http_client().unwrap().post("http://bad host/v1/messages");
        let e = mu_testutil::block_on(send(rb, &route, &CancellationToken::new())).unwrap_err();
        assert!(
            matches!(&e, ProviderError::Fatal(m) if m.starts_with("bad request to gateway at http://bad host")),
            "{e:?}"
        );
    }

    /// A stream that breaks after its opening usage reports that usage before the retry.
    #[test]
    fn a_failed_attempt_reports_the_usage_it_was_billed() {
        rt(async {
            let sse = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":1200,\"cache_read_input_tokens\":800,\"output_tokens\":1}}}\n\n";
            let (base, _) = fake_server(vec![Reply::new(200, sse).header("content-type", "text/event-stream")]).await;
            let (p, d) = providers(entry("test-key", &base));
            let (spec, _) = p.resolve("anthropic/claude-sonnet-5-5").unwrap();
            let msgs = [Message::user("ping")];
            let req = Request {
                model: &spec,
                thinking: Rc::new(Cell::new(Thinking::Off)),
                system: "",
                tools: &[],
                messages: &msgs,
                max_tokens: Some(100),
                session_id: None,
            };
            let cancel = CancellationToken::new();
            let (c2, mut billed) = (cancel.clone(), Vec::new());
            let mut ev = |e: StreamEvent| match e {
                StreamEvent::FailedAttemptUsage(u) => billed.push(u.input),
                StreamEvent::Retry { .. } => c2.cancel(),
                _ => {}
            };
            let r = p.stream(&req, &cancel, &mut ev).await;
            assert!(matches!(r, Err(ProviderError::Aborted)), "{r:?}");
            assert_eq!(billed, [1200]);
            let _ = std::fs::remove_dir_all(d);
        });
    }

    /// The key is sent only to the configured host: a redirect is returned, not followed.
    #[test]
    fn a_redirect_is_not_followed_so_the_key_stays_home() {
        rt(async {
            let (base, seen) =
                fake_server(vec![Reply::new(302, "").header("location", "http://127.0.0.1:9/elsewhere")]).await;
            let (p, d) = providers(entry("test-key", &base));
            let e = turn(&p, Thinking::Off, &mut Vec::new()).await.unwrap_err();
            assert!(e.to_string().starts_with("HTTP 302"), "{e}");
            assert_eq!(seen.lock().unwrap().len(), 1);
            let _ = std::fs::remove_dir_all(d);
        });
    }
}

#[cfg(test)]
mod contract_native_anthropic_tests {
    use super::*;
    use crate::auth::store::{Entry, Store};
    use mu_base::tool::ToolDef;

    /// Two turns against the real API: thinking with a tool call, then the tool result with the
    /// thinking block replayed. Needs `ANTHROPIC_API_KEY`; `ANTHROPIC_CONTRACT_MODEL` picks the model.
    #[test]
    #[ignore = "contract: calls the real Anthropic API; set ANTHROPIC_API_KEY"]
    fn contract_native_anthropic() {
        if std::env::var("ANTHROPIC_API_KEY").is_err() {
            eprintln!("skipped contract_native_anthropic: ANTHROPIC_API_KEY is not set");
            return;
        }
        let model = std::env::var("ANTHROPIC_CONTRACT_MODEL").unwrap_or_else(|_| "claude-sonnet-5-5".into());
        let d = std::env::temp_dir().join(format!("mu-contract-{}", uuid::Uuid::new_v4()));
        let store = Store::at(d.join("auth.json"));
        store.set("anthropic", Entry::reference("$ANTHROPIC_API_KEY").unwrap()).unwrap();
        let p = Providers::with_store(Rc::new(Configs::default()), no_gateway(), store);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (spec, _) = p.resolve(&format!("anthropic/{model}")).unwrap();
            assert!(spec.native);
            let tools = [ToolDef {
                name: "get_word".into(),
                description: "Returns the secret word.".into(),
                schema: json!({"type":"object","properties":{},"additionalProperties":false}),
            }];
            let mut msgs = vec![Message::user("Call get_word, then tell me the word it returned.")];
            let cancel = CancellationToken::new();
            let mut last = None;
            for turn in 0..3 {
                let req = Request {
                    model: &spec,
                    thinking: Rc::new(Cell::new(Thinking::High)),
                    system: "Use tools when asked.",
                    tools: &tools,
                    messages: &msgs,
                    max_tokens: Some(8000),
                    session_id: Some("contract"),
                };
                let reply = p.stream(&req, &cancel, &mut |_| {}).await.unwrap_or_else(|e| panic!("turn {turn}: {e}"));
                let Message::Assistant { content, stop_reason, usage, .. } = &reply else { panic!() };
                if turn > 0 {
                    assert!(usage.cache_read > 0 || usage.cache_write > 0, "prompt caching shows in usage: {usage:?}");
                }
                let calls: Vec<(String, String)> = content
                    .iter()
                    .filter_map(|b| match b {
                        Block::ToolCall { id, name, .. } => Some((id.clone(), name.clone())),
                        _ => None,
                    })
                    .collect();
                last = Some((*stop_reason, content.clone()));
                msgs.push(reply.clone());
                if calls.is_empty() {
                    break;
                }
                for (id, name) in calls {
                    msgs.push(Message::ToolResult {
                        tool_call_id: id,
                        tool_name: name,
                        content: vec![Block::text("plover")],
                        is_error: false,
                        timestamp: 0,
                        details: None,
                    });
                }
            }
            let (stop, content) = last.unwrap();
            assert_eq!(stop, mu_base::message::StopReason::Stop);
            let text: String = content
                .iter()
                .filter_map(|b| if let Block::Text { text } = b { Some(text.as_str()) } else { None })
                .collect();
            assert!(text.to_lowercase().contains("plover"), "{text}");
        });
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(test)]
mod other_native_route_tests {
    use super::*;
    use crate::auth::store::{Entry, Store};
    use mu_base::models::Api;
    use mu_base::tool::ToolDef;
    use mu_testutil::block_on as rt;
    use mu_testutil::{Reply, fake_server};

    fn providers(provider: &str, key: &str, base: &str) -> (Providers, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("mu-route2-{}", uuid::Uuid::new_v4()));
        let store = Store::at(d.join("auth.json"));
        store.set(provider, Entry { base_url: Some(base.into()), ..Entry::literal(key) }).unwrap();
        let p = Providers::with_store(Rc::new(Configs::default()), no_gateway(), store);
        (p, d)
    }

    async fn run(p: &Providers, sel: &str, level: Thinking) -> Result<Message, ProviderError> {
        let (spec, _) = p.resolve(sel).unwrap();
        assert!(spec.native);
        let msgs = [Message::user("hi")];
        let tools = [ToolDef { name: "read".into(), description: "d".into(), schema: json!({"type":"object"}) }];
        let req = Request {
            model: &spec,
            thinking: Rc::new(Cell::new(level)),
            system: "sys",
            tools: &tools,
            messages: &msgs,
            max_tokens: Some(1000),
            session_id: Some("sess-1"),
        };
        p.stream(&req, &CancellationToken::new(), &mut |_| {}).await
    }

    #[test]
    fn openai_goes_to_responses_with_a_bearer_key() {
        rt(async {
            let sse = include_str!("wire/testdata/responses/text.sse");
            let (base, seen) = fake_server(vec![Reply::new(200, sse)]).await;
            let (p, d) = providers("openai", "sk-openai-ROUTE0123456789", &base);
            let m = run(&p, "openai/gpt-5.5", Thinking::High).await.unwrap();
            let Message::Assistant { api, provider, content, .. } = &m else { panic!() };
            assert_eq!((api.as_str(), provider.as_str()), ("openai-responses", "openai"));
            assert!(matches!(&content[0], Block::Text { text } if text == "Hello ✓"));
            let raw = seen.lock().unwrap()[0].clone();
            let head = raw.split("\r\n\r\n").next().unwrap().to_lowercase();
            assert!(head.starts_with("post /responses "), "{head}");
            assert!(head.contains("authorization: bearer sk-openai-route0123456789"), "{head}");
            assert!(!head.contains("x-api-key") && !head.contains("anthropic"), "{head}");
            let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], "gpt-5.5");
            assert_eq!(body["store"], false);
            assert_eq!(body["prompt_cache_key"], "sess-1");
            assert_eq!(body["reasoning"]["effort"], "high");
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn gateway_advertised_persistent_is_sent_on_the_first_responses_request() {
        let _home = mu_testutil::home();
        rt(async {
            let (base, seen) = fake_server(vec![
                Reply::new(200, r#"{"data":[{"id":"openai-codex/gpt-6.3-astra"}]}"#),
                Reply::new(200, r#"{"models":[{"provider":"openai-codex","id":"gpt-6.3-astra","api":"openai-codex-responses","thinking":{"efforts":["high","max","persistent"]}}]}"#),
                Reply::new(200, include_str!("wire/testdata/responses/text.sse")),
            ]).await;
            let gateway = endpoint::GatewaySource::new(endpoint::start_fn(move || {
                let base = base.clone();
                async move { Ok((base, "fake-gateway-bearer".into())) }
            }));
            let p = Providers::with_store(
                Rc::new(Configs::default()),
                gateway,
                Store::at(mu_common::paths::profile_home().join("auth.json")),
            );
            let (spec, _) = p.resolve("openai-codex/gpt-6.3-astra").unwrap();
            assert!(!spec.takes_persistent(), "before discovery");
            let msg = p
                .stream(
                    &Request {
                        model: &spec,
                        thinking: Rc::new(Cell::new(Thinking::Persistent)),
                        system: "sys",
                        tools: &[],
                        messages: &[Message::user("hi")],
                        max_tokens: None,
                        session_id: None,
                    },
                    &CancellationToken::new(),
                    &mut |_| {},
                )
                .await
                .unwrap();
            assert!(matches!(msg, Message::Assistant { api, .. } if api == "openai-responses"));
            assert!(p.resolve(&spec.id).unwrap().0.takes_persistent(), "after discovery");
            let seen = seen.lock().unwrap();
            assert!(seen[0].starts_with("GET /v1/models "));
            assert!(seen[1].starts_with("GET /v1/pi/models "));
            assert!(seen[2].starts_with("POST /v1/responses "));
            let body: Value = serde_json::from_str(seen[2].split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], "openai-codex/gpt-6.3-astra");
            assert_eq!(body["reasoning"]["effort"], "persistent");
        });
    }

    #[test]
    fn baseten_goes_to_chat_completions() {
        rt(async {
            let sse = include_str!("wire/testdata/completions/interleaved.sse");
            let (base, seen) = fake_server(vec![Reply::new(200, sse)]).await;
            let (p, d) = providers("baseten", "bt-ROUTE0123456789", &base);
            let m = run(&p, "baseten/moonshotai/Kimi-K3", Thinking::High).await.unwrap();
            let Message::Assistant { api, content, .. } = &m else { panic!() };
            assert_eq!(api, "openai-completions");
            assert!(content.iter().any(|b| matches!(b, Block::ToolCall { name, .. } if name == "read")), "{content:?}");
            let raw = seen.lock().unwrap()[0].clone();
            let head = raw.split("\r\n\r\n").next().unwrap().to_lowercase();
            assert!(head.starts_with("post /chat/completions "), "{head}");
            assert!(head.contains("authorization: bearer bt-route0123456789"), "{head}");
            let body: Value = serde_json::from_str(raw.split("\r\n\r\n").nth(1).unwrap()).unwrap();
            assert_eq!(body["model"], "moonshotai/Kimi-K3");
            assert_eq!(body["reasoning_effort"], "high");
            assert_eq!(body["stream"], true);
            let _ = std::fs::remove_dir_all(d);
        });
    }

    #[test]
    fn a_provider_without_a_key_still_goes_to_the_gateway() {
        let (p, d) = providers("anthropic", "sk-ant-api03-ONLYANTHROPIC0123", "http://127.0.0.1:1");
        let (spec, _) = p.resolve("openai/gpt-5.5").unwrap();
        assert!(!spec.native && spec.api == Api::AnthropicMessages);
        let (spec, _) = p.resolve("modal/some/model").unwrap();
        assert!(!spec.native);
        let _ = std::fs::remove_dir_all(d);
    }

    #[tokio::test]
    async fn a_gateway_model_with_no_gateway_fails_naming_the_model() {
        let (p, d) = providers("anthropic", "test-key", "http://127.0.0.1:1");
        let (spec, _) = p.resolve("openai/gpt-5.5").unwrap();
        let msgs = [Message::user("hi")];
        let req = Request {
            model: &spec,
            thinking: Rc::new(Cell::new(Thinking::Off)),
            system: "sys",
            tools: &[],
            messages: &msgs,
            max_tokens: Some(1000),
            session_id: None,
        };
        let e = p.stream(&req, &CancellationToken::new(), &mut |_| {}).await.unwrap_err();
        assert!(
            matches!(&e, ProviderError::Fatal(m) if m.contains("openai/gpt-5.5") && m.contains("goes through the gateway")),
            "{e:?}"
        );
        let _ = std::fs::remove_dir_all(d);
    }
}
