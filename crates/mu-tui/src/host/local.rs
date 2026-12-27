//! The host that runs in the UI's own process: it answers from the provider registry, the context
//! and the plugin host, which are what the UI used to hold itself.

use super::{Answer, Host, HostInfo, Pushed};
use mu_common::paths::Home;
use mu_front::plans::HandedOut;
use mu_provider::provider::client::Providers;
use mu_tools::context::Context;
use mu_tools::plugin::host::PluginHost;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// What the handlers work on.
pub struct Local {
    pub providers: Rc<Providers>,
    ctx: RefCell<Rc<Context>>,
    pub plugins: Rc<PluginHost>,
    cwd: RefCell<PathBuf>,
    /// Counts working-directory switches, so a slow context load that lost the race is dropped.
    cwd_seq: Cell<u64>,
    pub profile_home: PathBuf,
    pub(super) home: Home,
    pub(super) permissions_flag: Option<mu_base::permissions::PermissionMode>,
    /// The default for `Local::push`, which handlers use instead.
    push: UnboundedSender<Pushed>,
    /// The files this connection offered the UI for editing.
    pub handed_out: HandedOut,
    pub(super) sessions: super::sessions::Held,
    pub(super) chatgpt: super::chatgpt::Held,
    pub(super) mcp_login: super::mcp_login::Held,
    pub(super) gateway: super::gateway_login::Held,
    pub(super) mcp: super::mcp::Held,
    pub(super) imports: Previews<super::models::Preview>,
    pub(super) dependencies: super::dependencies::Held,
}

/// What recent listings showed, each under its own random token: a later listing replaces none, and
/// only the oldest is dropped.
pub(super) struct Previews<T>(RefCell<VecDeque<(String, T)>>);

impl<T> Default for Previews<T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<T: Clone> Previews<T> {
    const KEPT: usize = 32;

    pub fn hold(&self, shown: T) -> String {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut held = self.0.borrow_mut();
        if held.len() == Self::KEPT {
            held.pop_front();
        }
        held.push_back((token.clone(), shown));
        token
    }

    pub fn get(&self, token: &str) -> Option<T> {
        self.0.borrow().iter().find(|(t, _)| t == token).map(|(_, shown)| shown.clone())
    }
}

impl Local {
    pub fn cwd(&self) -> PathBuf {
        self.cwd.borrow().clone()
    }

    pub fn ctx(&self) -> Rc<Context> {
        self.ctx.borrow().clone()
    }

    /// Where the running call's pushed values go. A handler takes it while the call or its pending future
    /// runs, before spawning: a spawned task does not see a `call_with_push` sender.
    pub fn push(&self) -> UnboundedSender<Pushed> {
        CALL_PUSH.try_with(Clone::clone).unwrap_or_else(|_| self.push.clone())
    }

    /// Moves to `cwd`; returns the switch number to pass to `set_ctx`.
    pub fn set_cwd(&self, cwd: PathBuf) -> u64 {
        *self.cwd.borrow_mut() = cwd;
        let n = self.cwd_seq.get() + 1;
        self.cwd_seq.set(n);
        n
    }

    /// Installs the context loaded for switch `seq`; false (and nothing changes) when another switch came since.
    pub fn set_ctx(&self, seq: u64, ctx: Context) -> bool {
        let current = self.cwd_seq.get() == seq;
        if current {
            *self.ctx.borrow_mut() = Rc::new(ctx);
        }
        current
    }
}

tokio::task_local! {
    static CALL_PUSH: UnboundedSender<Pushed>;
}

/// Calls a host in this process, sending what this call pushes, also from the tasks it starts, to `push`
/// instead of the host's `pushed` stream. A remote host's pushes are not redirected.
pub fn call_with_push(host: &dyn Host, name: &str, args: Value, push: UnboundedSender<Pushed>) -> Answer {
    match CALL_PUSH.sync_scope(push.clone(), || host.call(name, args)) {
        Answer::Pending(f) => Answer::Pending(Box::pin(CALL_PUSH.scope(push, f))),
        ready => ready,
    }
}

pub type Handler = fn(&Rc<Local>, Value) -> Answer;

/// The calls the local host answers, by name. Each surface module adds its own in `register`.
#[derive(Default)]
pub struct Registry(HashMap<&'static str, Handler>);

impl Registry {
    pub fn add(&mut self, name: &'static str, handler: Handler) {
        let was = self.0.insert(name, handler);
        debug_assert!(was.is_none(), "host call {name} is registered twice");
    }
}

pub struct LocalHost {
    local: Rc<Local>,
    info: HostInfo,
    handlers: HashMap<&'static str, Handler>,
    pushed: RefCell<Option<UnboundedReceiver<Pushed>>>,
}

impl LocalHost {
    pub fn new(providers: Rc<Providers>, ctx: Rc<Context>, plugins: Rc<PluginHost>, cwd: PathBuf) -> Self {
        Self::new_in(Home::from_env(), providers, ctx, plugins, cwd)
    }

    fn new_in(home: Home, providers: Rc<Providers>, ctx: Rc<Context>, plugins: Rc<PluginHost>, cwd: PathBuf) -> Self {
        let (push, pushed) = unbounded_channel();
        let info = HostInfo {
            home: home.dir().to_path_buf(),
            profile_home: home.profile_home(),
            tmp: std::env::temp_dir(),
            cwd: cwd.clone(),
            profile: home.profile().map(str::to_owned),
        };
        let mut registry = Registry::default();
        super::startup::register(&mut registry);
        super::completion::register(&mut registry);
        super::models::register(&mut registry);
        super::onboarding::register(&mut registry);
        super::keys::register(&mut registry);
        super::gateway_login::register(&mut registry);
        super::web::register(&mut registry);
        super::permissions::register(&mut registry);
        super::agent_defaults::register(&mut registry);
        super::remotes::register(&mut registry);
        super::github::register(&mut registry);
        super::diagnostics::register(&mut registry);
        super::chatgpt::register(&mut registry);
        super::mcp_login::register(&mut registry);
        super::custom::register(&mut registry);
        super::mcp::register(&mut registry);
        super::sessions::register(&mut registry);
        super::usage::register(&mut registry);
        super::plans::register(&mut registry);
        super::files::register(&mut registry);
        super::images::register(&mut registry);
        super::history::register(&mut registry);
        super::memory::register(&mut registry);
        super::state::register(&mut registry);
        super::cwd::register(&mut registry);
        super::context::register(&mut registry);
        super::review::register(&mut registry);
        super::dependencies::register(&mut registry);
        Self {
            local: Rc::new(Local {
                providers,
                ctx: RefCell::new(ctx),
                plugins,
                cwd: RefCell::new(cwd),
                cwd_seq: Cell::new(0),
                profile_home: info.profile_home.clone(),
                home,
                permissions_flag: None,
                push,
                handed_out: HandedOut::default(),
                sessions: super::sessions::Held::new(Vec::new()),
                chatgpt: Default::default(),
                mcp_login: Default::default(),
                gateway: Default::default(),
                mcp: Default::default(),
                imports: Default::default(),
                dependencies: Default::default(),
            }),
            info,
            handlers: registry.0,
            pushed: RefCell::new(Some(pushed)),
        }
    }

    pub fn with_permissions_flag(mut self, flag: Option<mu_base::permissions::PermissionMode>) -> Self {
        Rc::get_mut(&mut self.local).expect("the host is not shared yet").permissions_flag = flag;
        self
    }

    /// Lists agents on other machines beside this host's (`[sessions] sources`); set before the first call.
    pub fn with_session_sources(mut self, sources: Vec<Vec<String>>) -> Self {
        Rc::get_mut(&mut self.local).expect("the host is not shared yet").sessions =
            super::sessions::Held::new(sources);
        self
    }

    /// Answers the dependency calls from `engine` instead of this machine's; set before the first call.
    pub fn with_dependency_engine(mut self, engine: mu_deps::Engine) -> Self {
        Rc::get_mut(&mut self.local).expect("the host is not shared yet").dependencies.engine =
            std::sync::Arc::new(engine);
        self
    }

    /// Reads what the config says about the dependencies with `inputs` instead of the profile's config; set
    /// before the first call.
    pub fn with_dependency_inputs(mut self, inputs: impl Fn(&Path) -> mu_deps::Inputs + Send + Sync + 'static) -> Self {
        Rc::get_mut(&mut self.local).expect("the host is not shared yet").dependencies.inputs =
            std::sync::Arc::new(inputs);
        self
    }

    #[cfg(test)]
    pub(crate) fn local(&self) -> Rc<Local> {
        self.local.clone()
    }
}

impl Host for LocalHost {
    fn info(&self) -> &HostInfo {
        &self.info
    }

    fn call(&self, name: &str, args: Value) -> Answer {
        match self.handlers.get(name) {
            Some(h) => h(&self.local, args),
            None => Answer::Ready(Err(format!("the host has no call {name}"))),
        }
    }

    fn hand_out(&self, path: &Path) {
        self.local.handed_out.hand_out(path);
    }

    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
        self.pushed.borrow_mut().take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom::panel::Saved;
    use crate::host::keys::KeyFacts;
    use mu_front::host::credential::KeyChoice;
    use mu_front::host::endpoint::{EndpointDef, KeyStatus};
    use mu_provider::auth::chatgpt::{Account, DIRECT_SCOPE, Tokens};
    use mu_provider::auth::store::Entry;
    use serde_json::json;

    const ANTHROPIC_KEY: &str = "sk-test-anthropic-0123456789abcdef";
    const CUSTOM_KEY: &str = "sk-test-custom-0123456789abcdef";
    const ID_TOKEN: &str = "test-id-token-0123456789abcdef";
    const ACCESS_TOKEN: &str = "test-access-token-0123456789abcdef";
    const REFRESH_TOKEN: &str = "test-refresh-token-0123456789abcdef";
    const SECRETS: [&str; 5] = [ANTHROPIC_KEY, CUSTOM_KEY, ID_TOKEN, ACCESS_TOKEN, REFRESH_TOKEN];

    /// A host whose temp directories are removed when it drops.
    struct TestHost {
        host: LocalHost,
        _dirs: [mu_testutil::TempDir; 2],
    }

    impl std::ops::Deref for TestHost {
        type Target = LocalHost;
        fn deref(&self) -> &LocalHost {
            &self.host
        }
    }

    fn host() -> TestHost {
        let (ntx, _nrx) = unbounded_channel();
        host_with(PluginHost::new(vec![], vec![], ntx, Default::default()), |h| h)
    }

    fn host_with(plugins: Rc<PluginHost>, configure: impl FnOnce(LocalHost) -> LocalHost) -> TestHost {
        use mu_base::config::Configs;
        let gateway = mu_provider::provider::endpoint::GatewaySource::new(plugins.gateway_start())
            .with_plugin(plugins.gateway_peek(), plugins.gateway_prices());
        let auth_dir = mu_testutil::tmp();
        let auth = auth_dir.join("auth.json");
        let providers = Rc::new(Providers::for_tests_with_auth(Rc::new(Configs::default()), gateway, auth));
        let profile_dir = mu_testutil::tmp();
        let home = Home::at(profile_dir.to_path_buf()).with_mu_home(profile_dir.to_path_buf());
        let h = LocalHost::new_in(home, providers, Rc::new(Context::default()), plugins, "/".into());
        TestHost { host: configure(h), _dirs: [auth_dir, profile_dir] }
    }

    /// An SSH ed25519 identity from a seed: its private key text and its public key line.
    fn identity(seed: u8) -> (String, String) {
        use ssh_key::private::Ed25519Keypair;
        let key = ssh_key::PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]));
        (key.to_openssh(ssh_key::LineEnding::LF).unwrap().to_string(), key.public_key().to_openssh().unwrap())
    }

    /// State calls share the process's unlocked state and the wanted flag: one test at a time.
    fn state_serial() -> std::sync::MutexGuard<'static, ()> {
        static S: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let g = S.lock().unwrap_or_else(|e| e.into_inner());
        mu_common::sealed::lock();
        crate::host::state::set_wanted(false);
        crate::host::state::reset_failures();
        g
    }

    #[test]
    fn a_context_loaded_for_an_older_switch_is_dropped() {
        let h = host();
        let l = &h.local;
        let first = l.set_cwd("/a".into());
        let second = l.set_cwd("/b".into());
        assert_eq!(l.cwd(), PathBuf::from("/b"));
        let mut stale = Context::default();
        stale.warnings.push("stale".into());
        assert!(!l.set_ctx(first, stale));
        assert!(l.ctx().warnings.is_empty());
        let mut fresh = Context::default();
        fresh.warnings.push("fresh".into());
        assert!(l.set_ctx(second, fresh));
        assert_eq!(l.ctx().warnings, vec!["fresh".to_string()]);
    }

    fn ready(h: &LocalHost, name: &str, args: Value) -> Result<Value, String> {
        match h.call(name, args) {
            Answer::Ready(r) => r,
            Answer::Pending(_) => panic!("{name} did not answer at once"),
        }
    }

    /// Stores a key for a chat provider, a custom endpoint with its own key, and a ChatGPT sign-in.
    fn seed(h: &LocalHost) {
        let store = h.local.providers.store();
        ready(h, "save_key", json!(["anthropic", KeyChoice::literal(ANTHROPIC_KEY), null])).unwrap();
        let saved = Saved {
            id: "lab".into(),
            provider: EndpointDef {
                label: String::new(),
                base_url: "https://lab.example/v1".into(),
                keyless: false,
                discover: true,
                models: Default::default(),
            },
            entry: Some(KeyChoice::literal(CUSTOM_KEY)),
            editing: false,
            key_changed: true,
            listed: None,
        };
        ready(h, "custom_save", json!(saved)).unwrap();
        store
            .chatgpt_save(Account {
                client_id: "oaiapp_test".into(),
                subject: "user-test".into(),
                email: Some("me@example.com".into()),
                tokens: Some(Tokens {
                    id_token: ID_TOKEN.into(),
                    access_token: ACCESS_TOKEN.into(),
                    refresh_token: REFRESH_TOKEN.into(),
                    refresh_at: 0,
                    scopes: vec![DIRECT_SCOPE.into()],
                }),
                added: "2026-01-01T00:00:00Z".into(),
            })
            .unwrap();
    }

    #[test]
    fn no_host_reply_carries_a_stored_secret() {
        use base64::Engine;
        let _g = state_serial();
        let h = host();
        seed(&h);
        crate::host::state::set_wanted(true);
        let (private, public) = identity(7);
        let dk_like = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
        // Calls that need arguments to say anything about a credential; every other call is made with `null`.
        let with_args = [
            ("key_target", json!("anthropic")),
            ("custom_get", json!("lab")),
            ("custom_get", json!("missing")),
            ("custom_env", json!("ANTHROPIC_API_KEY")),
            ("remove_key", json!("nothing-stored")),
            ("state_init", json!({"recipients": [public]})),
            ("state_unlock", json!({"dk": dk_like})),
            ("state_add_recipient", json!({"recipient": public})),
            ("state_remove_recipient", json!({"fingerprint": "SHA256:none"})),
        ];
        let mut names: Vec<&str> = h.handlers.keys().copied().collect();
        names.sort_unstable();
        for (name, _) in &with_args {
            assert!(names.contains(name), "the walk names a call that is not registered: {name}");
        }
        // These change what is stored, so they run after the rest have read it.
        let last = ["chatgpt_sign_out", "chatgpt_forget"];
        // Starts a sign-in's callback listener, which needs the UI's local set; its own tests run it.
        let starts = ["chatgpt_start"];
        let mut walked = 0;
        for name in names.iter().filter(|n| !last.contains(n) && !starts.contains(n)).chain(&last) {
            let mut calls: Vec<Value> = vec![Value::Null];
            calls.extend(with_args.iter().filter(|(n, _)| n == name).map(|(_, a)| a.clone()));
            for args in calls {
                // A call that waits (the network, a child program) is not run; its future is dropped.
                if let Answer::Ready(reply) = h.call(name, args) {
                    let text = format!("{reply:?}");
                    for secret in SECRETS.iter().chain(&[dk_like.as_str(), private.as_str()]) {
                        assert!(!text.contains(secret), "{name} replied with a stored secret: {text}");
                    }
                    walked += 1;
                }
            }
        }
        assert!(walked > 20, "only {walked} replies were read");
        mu_common::sealed::lock();
        crate::host::state::set_wanted(false);
    }

    fn status(h: &LocalHost) -> crate::host::state::StateStatus {
        serde_json::from_value(ready(h, "state_status", Value::Null).unwrap()).unwrap()
    }

    #[test]
    fn a_state_key_is_set_up_locked_and_unlocked_through_the_host_without_a_reply_carrying_a_key() {
        use base64::Engine;
        use mu_common::sealed::{self, Kind, Wrapped};
        let _g = state_serial();
        let h = host();
        let home = h.local.profile_home.clone();
        let (private, public) = identity(1);
        let s = status(&h);
        assert!(!s.enabled && !s.initialised && !s.locked && s.kind.is_none());
        assert!(ready(&h, "state_init", json!({"recipients": [public]})).is_err(), "not turned on");

        crate::host::state::set_wanted(true);
        assert!(status(&h).needs_init());
        assert!(ready(&h, "state_wrapped", Value::Null).is_err(), "nothing to unwrap yet");
        let mut replies = vec![ready(&h, "state_init", json!({"recipients": [public]})).unwrap()];
        assert_eq!(
            status(&h),
            crate::host::state::StateStatus {
                enabled: true,
                initialised: true,
                locked: false,
                kind: Some(Kind::Recipients),
            }
        );
        assert!(ready(&h, "state_init", json!({"recipients": [public]})).is_err(), "only once");
        assert!(sealed::is_initialised(&home));

        sealed::lock();
        let s = status(&h);
        assert!(s.locked && !s.needs_init());
        let wrapped = ready(&h, "state_wrapped", Value::Null).unwrap();
        replies.push(wrapped.clone());
        let w: Wrapped = serde_json::from_value(wrapped).unwrap();
        let dk = sealed::unwrap_with_identity(&w, &private, None).unwrap();
        let dk_text = base64::engine::general_purpose::STANDARD.encode(dk.as_bytes());
        replies.push(ready(&h, "state_unlock", json!({"dk": dk_text})).unwrap());
        assert!(!status(&h).locked && sealed::is_unlocked());
        assert!(ready(&h, "state_wrapped", Value::Null).is_err(), "only while locked");

        let (_, other) = identity(2);
        replies.push(ready(&h, "state_add_recipient", json!({"recipient": other})).unwrap());
        assert_eq!(replies.last().unwrap().as_array().unwrap().len(), 2);
        let fp = replies.last().unwrap()[1]["fingerprint"].as_str().unwrap().to_string();
        replies.push(ready(&h, "state_remove_recipient", json!({"fingerprint": fp})).unwrap());
        assert_eq!(replies.last().unwrap().as_array().unwrap().len(), 1);
        replies.push(status_value(&h));
        let text = format!("{replies:?}");
        assert!(!text.contains(&dk_text) && !text.contains(&private), "a reply carried a key: {text}");

        sealed::lock();
        assert!(
            ready(&h, "state_add_recipient", json!({"recipient": other})).is_err(),
            "a locked agent changes nothing"
        );
        crate::host::state::set_wanted(false);
    }

    fn status_value(h: &LocalHost) -> Value {
        ready(h, "state_status", Value::Null).unwrap()
    }

    #[test]
    fn a_wrong_key_is_refused_and_only_a_few_are_tried_a_minute() {
        use base64::Engine;
        let _g = state_serial();
        let h = host();
        let (_, public) = identity(3);
        crate::host::state::set_wanted(true);
        ready(&h, "state_init", json!({"recipients": [public]})).unwrap();
        mu_common::sealed::lock();
        let wrong = json!({"dk": base64::engine::general_purpose::STANDARD.encode([5u8; 32])});
        for _ in 0..5 {
            let e = ready(&h, "state_unlock", wrong.clone()).unwrap_err();
            assert!(e.contains("wrong key"), "{e}");
        }
        let e = ready(&h, "state_unlock", wrong).unwrap_err();
        assert!(e.contains("too many"), "{e}");
        assert!(ready(&h, "state_unlock", json!({"dk": "not base64!"})).is_err());
        assert!(status(&h).locked);
        crate::host::state::set_wanted(false);
    }

    #[test]
    fn the_key_rows_and_the_custom_endpoint_carry_labels_and_a_status_only() {
        let h = host();
        seed(&h);
        let facts: KeyFacts = serde_json::from_value(ready(&h, "key_rows", Value::Null).unwrap()).unwrap();
        let chatgpt = facts.chatgpt.expect("signed in");
        assert!(chatgpt.signed_in && chatgpt.plan_usage);
        assert_eq!(chatgpt.label, "me@example.com");

        let edit = ready(&h, "custom_get", json!("lab")).unwrap();
        assert_eq!(edit["status"], json!("Stored"));
        assert!(!edit.to_string().contains(CUSTOM_KEY), "the key is not in the reply: {edit}");
    }

    #[test]
    fn saving_with_the_stored_choice_keeps_the_stored_key() {
        let h = host();
        seed(&h);
        let edit = ready(&h, "custom_get", json!("lab")).unwrap();
        let def: EndpointDef = serde_json::from_value(edit["def"].clone()).unwrap();
        let saved = |entry: KeyChoice, key_changed| Saved {
            id: "lab".into(),
            provider: def.clone(),
            entry: Some(entry),
            editing: true,
            key_changed,
            listed: None,
        };
        let out = ready(&h, "custom_save", json!(saved(KeyChoice::Stored, false))).unwrap();
        assert_eq!(out, json!("Saved"));
        let store = h.local.providers.store();
        assert_eq!(store.get("lab").and_then(|e| e.key).as_deref(), Some(CUSTOM_KEY));

        // `Stored` is never written as a key.
        assert!(ready(&h, "custom_save", json!(saved(KeyChoice::Stored, true))).is_err());
        assert_eq!(store.get("lab").and_then(|e| e.key).as_deref(), Some(CUSTOM_KEY));
    }

    #[test]
    fn a_stored_command_crosses_as_its_program_and_keeping_it_leaves_the_reference_untouched() {
        let h = host();
        seed(&h);
        let store = h.local.providers.store();
        let command = "!pass show lab --flag arg-123";
        store.set("lab", Entry::reference(command).unwrap()).unwrap();
        let edit = ready(&h, "custom_get", json!("lab")).unwrap();
        assert!(!edit.to_string().contains("arg-123"), "{edit}");
        let status: KeyStatus = serde_json::from_value(edit["status"].clone()).unwrap();
        assert_eq!(status, KeyStatus::Command { label: "!pass …".into() });

        let def: EndpointDef = serde_json::from_value(edit["def"].clone()).unwrap();
        let saved = Saved {
            id: "lab".into(),
            provider: def,
            entry: Some(KeyChoice::Stored),
            editing: true,
            key_changed: false,
            listed: None,
        };
        assert_eq!(ready(&h, "custom_save", json!(saved)).unwrap(), json!("Saved"));
        assert_eq!(store.get("lab").and_then(|e| e.reference).as_deref(), Some(command));
    }

    fn probe(url: &str, key: Option<KeyChoice>) -> crate::custom::panel::Probe {
        crate::custom::panel::Probe { id: "lab".into(), base_url: url.into(), credential: key }
    }

    #[test]
    fn a_stored_key_is_checked_only_against_its_stored_url() {
        use crate::custom::panel::Fetch;
        use crate::host::custom::pin_probe;
        let h = host();
        seed(&h);
        let marked = || Some(KeyChoice::Stored);

        let ok = pin_probe(&h.local, probe("https://lab.example/v1/", marked())).unwrap();
        assert_eq!(ok.credential.and_then(|e| e.key).as_deref(), Some(CUSTOM_KEY));

        let Err(Fetch::Failed(m)) = pin_probe(&h.local, probe("https://evil.example/v1", marked())) else {
            panic!("a stored key went to another URL")
        };
        assert!(m.contains("https://lab.example/v1") && !m.contains(CUSTOM_KEY), "{m}");
        assert!(pin_probe(&h.local, probe("https://evil.example/v1", Some(KeyChoice::literal("typed")))).is_err());

        // An endpoint with no stored key takes the client's URL, and a marker has nothing to stand for.
        ready(&h, "remove_key", json!("lab")).unwrap();
        assert!(pin_probe(&h.local, probe("https://evil.example/v1", Some(KeyChoice::literal("typed")))).is_ok());
        assert!(matches!(pin_probe(&h.local, probe("https://lab.example/v1", marked())), Err(Fetch::Credential(_))));
    }

    #[test]
    fn without_a_chosen_gateway_models_and_logins_never_ask_one() {
        use crate::host::gateway_login::GATEWAY_LOGINS;
        use crate::host::models::{REFRESH_SOURCE, REFRESH_SOURCES};
        let h = host();
        let sources: Vec<String> = serde_json::from_value(ready(&h, REFRESH_SOURCES, Value::Null).unwrap()).unwrap();
        assert!(!sources.iter().any(|s| s == "gateway"), "{sources:?}");
        assert_eq!(ready(&h, GATEWAY_LOGINS, Value::Null).unwrap(), json!([]));
        let Answer::Pending(f) = h.call(REFRESH_SOURCE, json!("gateway")) else { panic!("a refresh is asynchronous") };
        assert_eq!(mu_testutil::block_on(f).unwrap(), Value::Null, "no gateway error for a gateway nobody chose");
    }

    #[test]
    fn model_rows_lists_persisted_antigravity_and_codex_caches_across_hosts() {
        use crate::host::models::{MODEL_ROWS, ModelKind, ModelRows};
        use mu_provider::model::{antigravity_models, codex_models};

        let _home = mu_testutil::home();
        let h1 = host();
        antigravity_models::save_models(
            &h1.local.providers.cfg().mu.antigravity,
            &[mu_antigravity::ModelInfo {
                id: "gemini-4-neon".into(),
                name: "Gemini 4 Neon".into(),
                description: None,
            }],
        );
        codex_models::save_models(
            &h1.local.providers.cfg().mu.codex,
            &[mu_codex::protocol::ModelInfo {
                id: "gpt-6.3-astra".into(),
                model: "gpt-6.3-astra".into(),
                display_name: "GPT-6.3 Astra".into(),
                description: String::new(),
                hidden: false,
                supported_reasoning_efforts: Vec::new(),
                default_reasoning_effort: None,
                input_modalities: Vec::new(),
            }],
        );

        // A fresh host sees both runtime lists from disk without probing either CLI.
        let h2 = host();
        let rows: ModelRows = serde_json::from_value(ready(&h2, MODEL_ROWS, Value::Null).unwrap()).unwrap();
        assert!(rows.rows.iter().any(|r| {
            r.id == "antigravity/gemini-4-neon"
                && r.kind == ModelKind::Runtime { runtime: "Antigravity".into(), detail: "Gemini 4 Neon".into() }
        }));
        assert!(rows.rows.iter().any(|r| {
            r.id == "codex/gpt-6.3-astra"
                && r.kind == ModelKind::Runtime { runtime: "Codex".into(), detail: "GPT-6.3 Astra".into() }
        }));
    }

    #[test]
    fn a_github_write_is_only_described_until_confirmed_and_a_bad_repository_never_reaches_github() {
        let h = host();
        let call = |args: Value| {
            let Answer::Pending(f) = h.call("github_write", args) else { panic!("a GitHub call is asynchronous") };
            mu_testutil::block_on(f)
        };
        let comment = |repo: &str, confirm: bool| json!({"repo": repo, "number": 7, "action": {"kind": "comment", "body": "hi"}, "confirm": confirm});
        let said = call(comment("acme/widget", false)).unwrap();
        assert_eq!(said["done"], false);
        assert!(said["summary"].as_str().unwrap().contains("acme/widget#7"), "{said}");
        assert!(call(comment("../widget", true)).unwrap_err().contains("owner/name"));
        assert!(call(json!({"repo": "acme/widget", "number": 7, "action": {"kind": "comment", "body": " "}})).is_err());
    }

    #[test]
    fn a_provider_key_is_checked_against_the_stored_url_and_the_client_names_none() {
        use crate::host::keys::{entry_of, pinned_base_url};
        let h = host();
        let store = h.local.providers.store();
        let typed = || entry_of(KeyChoice::literal("typed")).unwrap();
        assert_eq!(typed().base_url, None, "a choice carries no URL");
        assert_eq!(pinned_base_url(store, "anthropic", typed()).base_url, None, "no key is stored");
        let stored = Entry { base_url: Some("https://proxy.example/v1".into()), ..Entry::literal(ANTHROPIC_KEY) };
        store.set("anthropic", stored).unwrap();
        assert_eq!(pinned_base_url(store, "anthropic", typed()).base_url.as_deref(), Some("https://proxy.example/v1"));
        store.set("openai", Entry::literal("k")).unwrap();
        assert_eq!(pinned_base_url(store, "openai", typed()).base_url, None);
    }

    mod dependencies {
        use super::*;
        use mu_base::dependencies::{
            Action, DEPENDENCIES, DEPENDENCY_CANCEL, DEPENDENCY_PLAN, DEPENDENCY_RUN, DEPENDENCY_STEP, Dependency,
            Plan, PlanRequest, RunRequest, State, Step,
        };
        use mu_deps::{Engine, Inputs, Runtime, Scripts};
        use mu_testutil::{block_on_local, write_executable};
        use mu_tools::plugin::manifest::{Lifetime, Manifest};

        const PINS: &str = "omp = \"2.0.0\"\npi = \"3.0.0\"\n";

        /// A host over a temp `MU_HOME` with fake fetch scripts: they write a program that reports the version.
        struct Deps {
            h: TestHost,
            home: PathBuf,
            rx: UnboundedReceiver<Pushed>,
            _dir: mu_testutil::TempDir,
        }

        fn deps_with(plugins: Rc<PluginHost>, omp_script: Option<&str>) -> Deps {
            let dir = mu_testutil::tmp();
            let home = dir.path().join("home");
            std::fs::create_dir_all(home.join("bin")).unwrap();
            let config = home.join("config.toml");
            let engine = Engine {
                config_path: config.clone(),
                mu_home: home.clone(),
                host: "testhost".into(),
                predict_bin: home.join("bin/mu-predict"),
                scripts: Scripts {
                    omp: omp_script.map_or_else(
                        || {
                            "printf '#!/bin/sh\\necho omp/%s\\n' \"$1\" > \"$2\"; chmod +x \"$2\"; echo fetched-omp"
                                .to_string()
                        },
                        str::to_string,
                    ),
                    pi: "printf '#!/bin/sh\\necho %s\\n' \"$1\" > \"$2\"; chmod +x \"$2\"; echo fetched-pi".into(),
                },
                pins: PINS.into(),
                platform: Some("linux-x64"),
                gateway_url: false,
                path: vec![home.join("path")],
            };
            let root = dir.path().to_path_buf();
            let inputs = move |_: &Path| {
                // Commands that exist nowhere, so this machine's own claude/codex never leaks in.
                let gone = |n: &str| Runtime {
                    enabled: true,
                    used: true,
                    command: Some(root.join(n).display().to_string()),
                    config_dir: None,
                };
                let gateway_plugin = std::fs::read_to_string(&config)
                    .ok()
                    .and_then(|t| t.parse::<toml::Table>().ok())
                    .and_then(|t| t.get("gateway")?.get("plugin")?.as_str().map(str::to_string));
                Inputs {
                    gateway_plugin,
                    claude: gone("no-claude"),
                    codex: gone("no-codex"),
                    antigravity: gone("no-agy"),
                    config_dir: root.clone(),
                    ..Inputs::default()
                }
            };
            let h = host_with(plugins, |h| h.with_dependency_engine(engine).with_dependency_inputs(inputs));
            let rx = h.host.pushed().unwrap();
            Deps { h, home, rx, _dir: dir }
        }

        fn deps() -> Deps {
            let (ntx, _nrx) = unbounded_channel();
            deps_with(PluginHost::new(vec![], vec![], ntx, Default::default()), None)
        }

        async fn call(h: &LocalHost, name: &str, args: Value) -> Result<Value, String> {
            match h.call(name, args) {
                Answer::Ready(r) => r,
                Answer::Pending(f) => f.await,
            }
        }

        async fn plan(d: &Deps, id: &str, action: Action) -> Result<Plan, String> {
            let r = call(&d.h, DEPENDENCY_PLAN, json!(PlanRequest { id: id.into(), action })).await?;
            Ok(serde_json::from_value(r).unwrap())
        }

        async fn run(d: &Deps, plan: &str) -> Result<Value, String> {
            call(&d.h, DEPENDENCY_RUN, json!(RunRequest { plan: plan.into() })).await
        }

        async fn next(d: &mut Deps) -> Step {
            let p = d.rx.recv().await.expect("the host pushes until the run is done");
            assert_eq!(p.name, DEPENDENCY_STEP);
            serde_json::from_value(p.data).unwrap()
        }

        /// The lines of a run and how it ended.
        async fn finished(d: &mut Deps) -> (Vec<String>, Result<String, String>) {
            let mut lines = Vec::new();
            loop {
                match next(d).await {
                    Step::Output(l) => lines.push(l),
                    Step::Done(r) => return (lines, r),
                }
            }
        }

        fn bin(d: &Deps, name: &str, body: &str) {
            write_executable(d.home.join("bin").join(name), format!("#!/bin/sh\n{body}\n"));
        }

        fn state(list: &[Dependency], id: &str) -> State {
            list.iter().find(|d| d.id == id).unwrap().state
        }

        async fn list(d: &Deps) -> Vec<Dependency> {
            serde_json::from_value(call(&d.h, DEPENDENCIES, Value::Null).await.unwrap()).unwrap()
        }

        #[test]
        fn the_list_follows_what_is_installed() {
            block_on_local(async {
                let d = deps();
                assert_eq!(state(&list(&d).await, "omp"), State::Missing);
                bin(&d, "omp", "echo omp/2.0.0");
                assert_eq!(state(&list(&d).await, "omp"), State::Ok);
            });
        }

        #[test]
        fn a_run_needs_the_plan_the_host_stored_and_the_same_facts() {
            block_on_local(async {
                let d = deps();
                let e = run(&d, "omp-install-0").await.unwrap_err();
                assert!(e.contains("unknown plan"), "{e}");
                let p = plan(&d, "omp", Action::Install).await.unwrap();
                let e = run(&d, "omp-install-stale").await.unwrap_err();
                assert!(e.contains("unknown plan"), "{e}");

                // Another backend appears between the plan and the run: what the plan said no longer holds.
                bin(&d, "pi", "echo 3.0.0");
                let e = run(&d, &p.plan).await.unwrap_err();
                assert!(e.contains("changed since it was shown"), "{e}");
                assert!(!d.home.join("bin/omp").exists());
                assert!(run(&d, &p.plan).await.unwrap_err().contains("unknown plan"), "a refused plan is dropped");
            });
        }

        #[test]
        fn an_external_tool_has_a_plan_to_read_and_nothing_to_run() {
            block_on_local(async {
                let d = deps();
                let p = plan(&d, "claude", Action::Install).await.unwrap();
                assert!(!p.runnable && !p.guidance.is_empty());
                let e = run(&d, &p.plan).await.unwrap_err();
                assert!(e.contains("not installed by mu"), "{e}");
            });
        }

        #[test]
        fn a_plan_runs_once_and_its_steps_are_pushed() {
            block_on_local(async {
                let mut d = deps();
                let p = plan(&d, "omp", Action::Install).await.unwrap();
                assert!(p.runnable);
                assert_eq!(run(&d, &p.plan).await.unwrap(), Value::Null);
                let (lines, result) = finished(&mut d).await;
                assert!(lines.contains(&"fetched-omp".to_string()), "{lines:?}");
                assert!(result.is_ok(), "{result:?}");
                assert!(d.home.join("bin/omp").is_file());
                assert_eq!(state(&list(&d).await, "omp"), State::Ok);
                assert!(run(&d, &p.plan).await.unwrap_err().contains("unknown plan"));
            });
        }

        #[test]
        fn a_run_called_with_its_own_sender_pushes_only_there() {
            block_on_local(async {
                let mut d = deps();
                let p = plan(&d, "omp", Action::Install).await.unwrap();
                let (tx, mut rx) = unbounded_channel();
                let args = json!(RunRequest { plan: p.plan });
                let Answer::Pending(f) = call_with_push(&d.h.host, DEPENDENCY_RUN, args, tx) else {
                    panic!("a run is asynchronous")
                };
                f.await.unwrap();
                let mut steps = Vec::new();
                // Ends when the run's task drops the last sender.
                while let Some(pushed) = rx.recv().await {
                    assert_eq!(pushed.name, DEPENDENCY_STEP);
                    steps.push(serde_json::from_value::<Step>(pushed.data).unwrap());
                }
                assert!(steps.contains(&Step::Output("fetched-omp".into())), "{steps:?}");
                assert!(matches!(steps.last(), Some(Step::Done(Ok(_)))), "{steps:?}");
                assert!(d.rx.try_recv().is_err(), "nothing reached the host's own stream");
            });
        }

        #[test]
        fn a_second_backend_keeps_the_first_as_the_gateway_live() {
            let dir = mu_testutil::tmp();
            let manifest = |name: &str| Manifest {
                name: name.into(),
                command: vec!["true".into()],
                lifetime: Lifetime::Session,
                hooks: vec![],
                required_hooks: vec![],
                provider: Some("gateway".into()),
                tools: vec![],
                timeout: std::time::Duration::from_secs(1),
                dir: dir.path().to_path_buf(),
            };
            let (ntx, _nrx) = unbounded_channel();
            let plugins =
                PluginHost::new(vec![manifest("gateway"), manifest("gateway-pi")], vec![], ntx, Default::default());
            block_on_local(async {
                let mut d = deps_with(plugins.clone(), None);
                assert!(!plugins.gateway_available(), "two gateway plugins and no choice");
                bin(&d, "pi", "echo 3.0.0");
                let p = plan(&d, "omp", Action::Install).await.unwrap();
                run(&d, &p.plan).await.unwrap();
                let (_, result) = finished(&mut d).await;
                assert!(result.is_ok(), "{result:?}");
                let config = std::fs::read_to_string(d.home.join("config.toml")).unwrap();
                assert!(config.contains("[gateway]") && config.contains("plugin = \"gateway-pi\""), "{config}");
                assert!(plugins.gateway_available(), "the choice is live without a restart");
            });
        }

        #[test]
        fn cancelling_a_run_ends_it_with_cancelled() {
            let (ntx, _nrx) = unbounded_channel();
            block_on_local(async {
                let plugins = PluginHost::new(vec![], vec![], ntx, Default::default());
                let mut d = deps_with(plugins, Some("echo started; exec tail -f /dev/null"));
                let p = plan(&d, "omp", Action::Install).await.unwrap();
                run(&d, &p.plan).await.unwrap();
                assert_eq!(next(&mut d).await, Step::Output("started".into()));
                let e = run(&d, &p.plan).await.unwrap_err();
                assert!(e.contains("unknown plan"), "{e}");
                call(&d.h, DEPENDENCY_CANCEL, Value::Null).await.unwrap();
                assert_eq!(finished(&mut d).await, (vec![], Err("cancelled".to_string())));
                assert!(!d.home.join("bin/omp").exists());
                call(&d.h, DEPENDENCY_CANCEL, Value::Null).await.unwrap();
            });
        }

        #[test]
        fn only_one_run_goes_at_a_time() {
            block_on_local(async {
                let (ntx, _nrx) = unbounded_channel();
                let plugins = PluginHost::new(vec![], vec![], ntx, Default::default());
                let mut d = deps_with(plugins, Some("echo started; exec tail -f /dev/null"));
                let first = plan(&d, "omp", Action::Install).await.unwrap();
                run(&d, &first.plan).await.unwrap();
                assert_eq!(next(&mut d).await, Step::Output("started".into()));
                let second = plan(&d, "omp", Action::Install).await.unwrap();
                let e = run(&d, &second.plan).await.unwrap_err();
                assert!(e.contains("already running"), "{e}");
                call(&d.h, DEPENDENCY_CANCEL, Value::Null).await.unwrap();
                assert_eq!(finished(&mut d).await.1, Err("cancelled".to_string()));
            });
        }
    }
}
