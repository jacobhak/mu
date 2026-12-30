//! First-run setup of a draft: the checklist in its tile, the sheets its rows open, and the gate on its first
//! message. Every check and write goes to the draft's host, so it sets up the machine the agent will run on. A
//! message that cannot be sent yet goes back to the composer.

use super::*;
use crate::ux::buttons::ButtonFocus;
use crate::views::composer::Choices;
use crate::views::onboarding::{Card, CardRow, Step};
use crate::views::setup::{self, Common, Hit};
use crate::views::{form_group, form_row, meta, scroll_list, switch};
use gpui::{Action, Global, KeyBinding};
use mu_base::mcp::Level;
use mu_base::permissions::PermissionMode;
use mu_front::host::encode;
use mu_front::host::mcp::{FoundRow, MCP_ADD, MCP_SERVERS, McpServers, NewEntry};
use mu_front::host::models::{
    IMPORT_MODELS, IMPORT_OFFERS, ImportArgs, ImportOffersArgs, Imported, MODEL_ROWS, ModelRows, REFRESH_SOURCE,
    REFRESH_SOURCES,
};
use mu_front::host::onboarding::{Check, ModelReadiness, READINESS, Readiness, SET_DEFAULT, SetDefault};
use mu_front::host::permissions::{PERMISSIONS_SET_MODE, SetMode};
use mu_front::host::startup::ImportOffer;
use serde_json::Value;

const SIGN_IN: &str = "Sign in to another provider…";
const NOTE: &str = "Your message stays in the composer. Send it once permissions and a model are set.";

#[derive(Clone, Copy, PartialEq, Action)]
#[action(namespace = onboarding, no_json)]
struct SetupKey(Motion);

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    Up,
    Down,
    Toggle,
    Accept,
    Next,
    Previous,
    Dismiss,
}

struct KeysInstalled;
impl Global for KeysInstalled {}

fn install_keys(cx: &mut App) {
    if cx.has_global::<KeysInstalled>() {
        return;
    }
    cx.set_global(KeysInstalled);
    let mut keys = vec![KeyBinding::new("space", SetupKey(Motion::Toggle), Some("Onboarding"))];
    // The filter field is deeper than the sheet: its bindings are made at its own depth.
    for scope in ["Onboarding", "Onboarding > Input"] {
        keys.extend([
            KeyBinding::new("up", SetupKey(Motion::Up), Some(scope)),
            KeyBinding::new("down", SetupKey(Motion::Down), Some(scope)),
            KeyBinding::new("enter", SetupKey(Motion::Accept), Some(scope)),
            KeyBinding::new("tab", SetupKey(Motion::Next), Some(scope)),
            KeyBinding::new("shift-tab", SetupKey(Motion::Previous), Some(scope)),
            KeyBinding::new("escape", SetupKey(Motion::Dismiss), Some(scope)),
        ]);
    }
    cx.bind_keys(keys);
}

/// What was found on a host to copy.
#[derive(Default)]
struct Found {
    offers: Vec<ImportOffer>,
    servers: Vec<FoundRow>,
    /// Names the listing of `servers` to the host.
    mcp_preview: Option<String>,
    imported: bool,
    mcp_added: bool,
}

enum Sheet {
    Permissions,
    Model {
        rows: Option<Vec<String>>,
        filter: Entity<Line>,
        _sub: Subscription,
    },
    /// The switches, offers first, then servers.
    Import {
        on: Vec<bool>,
    },
}

struct Open {
    session: SessionKey,
    host: DraftHost,
    sheet: Sheet,
    selected: usize,
    buttons: ButtonFocus,
    status: Option<(bool, String)>,
    busy: bool,
}

#[derive(Default)]
pub(super) struct Onboarding {
    /// The window gates first messages and shows the checklist (not in scenes).
    on: bool,
    hosts: BTreeMap<DraftHost, Readiness>,
    found: BTreeMap<DraftHost, Found>,
    /// Permissions belong to the profile, but two drafts can have different session-only models.
    models: BTreeMap<(DraftHost, Option<String>), Option<ModelReadiness>>,
    /// The hosts and models a message has been cleared to go to.
    cleared: BTreeSet<(DraftHost, Option<String>)>,
    /// Drafts whose message was held back.
    blocked: BTreeSet<SessionKey>,
    /// Drafts whose model was chosen for the session only: a remote is told it even when it is this machine's.
    pub(super) pinned: BTreeSet<SessionKey>,
    /// The checklist has the keys.
    card: Option<(SessionKey, usize)>,
    open: Option<Open>,
    /// A sign-in opened from the model sheet, which comes back when it ends.
    signing_in: Option<(SessionKey, DraftHost)>,
    focus: Option<FocusHandle>,
}

impl Onboarding {
    pub(super) fn gating() -> Self {
        Self { on: true, ..Self::default() }
    }
}

/// The model the readiness check is asked about: none for a remote that keeps its own default.
fn selector(opts: &AgentOptions, start: &launch::AgentStart, host: &DraftHost, pinned: bool) -> Option<String> {
    let model = start.model.clone();
    match host {
        DraftHost::Remote(_) if !pinned => model.filter(|m| Some(m) != opts.draft.start.model.as_ref()),
        _ => model,
    }
}

async fn readiness(host: &HostProxy, selector: Option<String>) -> Result<Readiness, String> {
    decode(host.call(READINESS, encode(&Check { selector })).await)
}

/// A host older than the readiness calls, which this app sends to as before.
fn predates(error: &str) -> bool {
    error.contains("has no call") || error.contains("requires wire")
}

fn mode_title(mode: PermissionMode) -> (&'static str, &'static str) {
    match mode {
        PermissionMode::Ask => ("Ask first", "asks before edits and commands"),
        PermissionMode::Edits => ("Allow edits", "edits project files; commands still ask"),
        PermissionMode::Yolo => ("Unrestricted", "never asks: any edit or command"),
    }
}

const MODES: [PermissionMode; 3] = [PermissionMode::Ask, PermissionMode::Edits, PermissionMode::Yolo];

/// What the model picker lists: the roles that are set, then the models that are not hidden.
fn model_ids(rows: &ModelRows) -> Vec<String> {
    let (models, roles) = Choices::models_of(rows);
    let hidden = |m: &String| rows.excluded.as_ref().is_some_and(|e| e.contains(m));
    models.into_iter().enumerate().filter(|(i, m)| *i < roles || !hidden(m)).map(|(_, m)| m).collect()
}

/// The listed models, after every source is refreshed: a sign-in just made shows up.
async fn list_models(host: &HostProxy) -> Result<Vec<String>, String> {
    let sources: Vec<String> = decode(host.call(REFRESH_SOURCES, Value::Null).await)?;
    let mut failed = None;
    for source in sources {
        if let Err(e) = host.call(REFRESH_SOURCE, serde_json::json!(source)).await {
            failed = Some(format!("Cannot refresh the model source {source}: {e}"));
        }
    }
    let rows: ModelRows = decode(host.call(MODEL_ROWS, Value::Null).await)?;
    let ids = model_ids(&rows);
    match failed {
        Some(why) if ids.is_empty() => Err(why),
        None if ids.is_empty() && !rows.rows.is_empty() => Err("Every model is hidden from the picker".into()),
        _ => Ok(ids),
    }
}

impl Shell {
    fn draft_of(&self, key: SessionKey, cx: &App) -> Option<(launch::AgentStart, DraftHost)> {
        self.sessions.get(&key).and_then(|v| v.read(cx).setup_target())
    }

    fn draft_selector(&self, key: SessionKey, cx: &App) -> Option<(Option<String>, DraftHost)> {
        let (start, host) = self.draft_of(key, cx)?;
        if !self.sessions.get(&key)?.read(cx).is_draft() {
            return Some((start.model, host));
        }
        Some((selector(&self.opts, &start, &host, self.onboarding.pinned.contains(&key)), host))
    }

    /// Every draft on `host` that did not choose a mode takes the one a new profile saved there.
    fn apply_saved_mode(&mut self, host: &DraftHost, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.onboarding.hosts.get(host).filter(|r| r.new_profile).and_then(|r| r.saved_permission);
        let Some(mode) = saved else { return };
        for view in self.sessions.values() {
            if view.read(cx).draft_start().is_some_and(|(_, h)| h == *host) {
                view.update(cx, |v, cx| v.inherit_draft_permissions(mode, window, cx));
            }
        }
    }

    /// Asks each new draft's host what it has to set up, and gives each draft its checklist.
    pub(super) fn sync_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.onboarding.on {
            return;
        }
        if self.onboarding.focus.as_ref().is_some_and(|f| !f.is_focused(window)) {
            self.onboarding.card = None;
        }
        for view in self.sessions.values() {
            view.update(cx, |v, _| v.set_gate_first(true));
        }
        let drafts: Vec<(SessionKey, DraftHost)> =
            self.sessions.iter().filter_map(|(k, v)| v.read(cx).setup_target().map(|(_, h)| (*k, h))).collect();
        for (key, host) in &drafts {
            if let Some((selector, _)) = self.draft_selector(*key, cx)
                && !self.onboarding.models.contains_key(&(host.clone(), selector))
            {
                self.check_host(*key, host.clone(), window, cx);
            }
            self.apply_saved_mode(host, window, cx);
        }
        // A draft that got its agent loses its checklist too.
        let sessions: Vec<(SessionKey, Entity<SessionView>)> =
            self.sessions.iter().map(|(k, v)| (*k, v.clone())).collect();
        for (key, view) in sessions {
            let host = view.read(cx).setup_target().map(|(_, h)| h);
            let card = host.and_then(|host| self.setup_card_of(key, &host, cx));
            view.update(cx, |v, cx| v.set_setup_card(card, cx));
        }
    }

    fn check_host(&mut self, key: SessionKey, host: DraftHost, window: &mut Window, cx: &mut Context<Self>) {
        let Some((selector, _)) = self.draft_selector(key, cx) else { return };
        // A remote not listed yet has no host process: it is asked once it has one.
        let Some(proxy) = self.host_for(&host, window, cx) else { return };
        self.onboarding.models.entry((host.clone(), selector.clone())).or_default();
        cx.spawn_in(window, async move |this, cx| {
            let reply = readiness(&proxy, selector.clone()).await;
            let new = reply.as_ref().is_ok_and(|r| r.new_profile);
            let found = if new { Some(find(&proxy).await) } else { None };
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if let Ok(r) = reply {
                    this.learned(key, host.clone(), selector, r, window, cx);
                } else {
                    this.onboarding.models.insert((host.clone(), selector), None);
                }
                // An open import sheet keeps the listing it shows: its switches and previews belong to it.
                let shown = this
                    .onboarding
                    .open
                    .as_ref()
                    .is_some_and(|o| o.host == host && matches!(o.sheet, Sheet::Import { .. }));
                match found {
                    Some(Ok(found)) => {
                        if !shown {
                            this.onboarding.found.insert(host.clone(), found);
                        }
                    }
                    Some(Err(why)) => this.note = Some(format!("Cannot look for settings to copy: {why}").into()),
                    None => {}
                }
                this.after_change(window, cx);
            });
        })
        .detach();
    }

    /// The host's answer: the gate is opened if it says so, and a new profile's saved choice is the draft's.
    fn learned(
        &mut self,
        key: SessionKey,
        host: DraftHost,
        selector: Option<String>,
        r: Readiness,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = (host.clone(), selector);
        self.onboarding.models.insert(target.clone(), Some(r.model.clone()));
        if r.can_send() {
            self.onboarding.cleared.insert(target);
            self.onboarding.blocked.remove(&key);
        } else {
            self.onboarding.cleared.remove(&target);
        }
        self.onboarding.hosts.insert(host.clone(), r);
        self.apply_saved_mode(&host, window, cx);
        self.show_default_models(window, cx);
    }

    /// A draft whose model was not chosen shows what it will start with: this machine's default, or the default its
    /// remote reported (`default` until it has).
    pub(super) fn show_default_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let views: Vec<(SessionKey, Entity<SessionView>)> =
            self.sessions.iter().map(|(k, v)| (*k, v.clone())).collect();
        for (key, view) in views {
            let Some((start, host)) = view.read(cx).draft_start() else { continue };
            if self.onboarding.pinned.contains(&key) || start.model != self.opts.draft.start.model {
                continue;
            }
            let spec = match &host {
                DraftHost::Local => start.model,
                remote => self.onboarding.hosts.get(remote).and_then(|r| r.default_model.clone()),
            };
            view.update(cx, |v, cx| v.show_default_model(spec.as_deref(), window, cx));
        }
    }

    /// The checklist a draft on `host` shows: a new profile's, or what stops a held message.
    fn setup_card_of(&self, key: SessionKey, host: &DraftHost, cx: &App) -> Option<Card> {
        let r = self.onboarding.hosts.get(host)?;
        let model = if self.onboarding.on {
            let (selector, _) = self.draft_selector(key, cx)?;
            self.onboarding.models.get(&(host.clone(), selector))?.as_ref()?
        } else {
            &r.model
        };
        let blocked = self.onboarding.blocked.contains(&key)
            && (r.permission_required || !matches!(model, ModelReadiness::Ready { .. }));
        if !r.new_profile && !blocked {
            return None;
        }
        let model = match model {
            ModelReadiness::Ready { selector } => (true, selector.clone(), "Change…"),
            ModelReadiness::NoModel => (false, "Required. Sign in to a provider, then pick a model".into(), "Set Up…"),
            ModelReadiness::Blocked { message, .. } => (false, message.clone(), "Fix…"),
        };
        let mut rows = Vec::new();
        if r.new_profile {
            // An agent that runs already has its place.
            if self.sessions.get(&key).is_some_and(|v| v.read(cx).is_draft()) {
                rows.push(CardRow {
                    step: Step::Place,
                    done: true,
                    title: "Project and host",
                    detail: match host {
                        DraftHost::Local => "this machine".into(),
                        DraftHost::Remote(name) => name.clone(),
                    },
                    action: "Change…",
                });
            }
            rows.push(CardRow {
                step: Step::Permissions,
                done: r.saved_permission.is_some(),
                title: "Permissions",
                detail: match r.saved_permission {
                    Some(mode) => format!("{}: {}", mode_title(mode).0, mode_title(mode).1),
                    None => "Required. What mu may do without asking".into(),
                },
                action: if r.saved_permission.is_some() { "Change…" } else { "Choose…" },
            });
        }
        rows.push(CardRow { step: Step::Model, done: model.0, title: "Model", detail: model.1, action: model.2 });
        if r.new_profile
            && let Some(found) = self.onboarding.found.get(host)
        {
            if !found.offers.is_empty() {
                let sources: Vec<&str> = found.offers.iter().map(|o| o.source.as_str()).collect();
                rows.push(CardRow {
                    step: Step::Import,
                    done: found.imported,
                    title: "Import settings",
                    detail: format!("Optional. Found: {}", sources.join(", ")),
                    action: "Review…",
                });
            }
            if !found.servers.is_empty() {
                rows.push(CardRow {
                    step: Step::Mcp,
                    done: found.mcp_added,
                    title: "MCP servers",
                    detail: format!("Optional. {} found in your other tools", found.servers.len()),
                    action: "Review…",
                });
            }
        }
        let selected = self.onboarding.card.filter(|c| c.0 == key).map(|c| c.1.min(rows.len() - 1));
        Some(Card { rows, selected, note: NOTE })
    }

    /// A draft's first message: it goes when its host says the message can be sent, else it stays in the composer
    /// and the checklist takes the keys.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn gated_start(
        &mut self,
        key: SessionKey,
        stamp: Instant,
        start: launch::AgentStart,
        cwd: PathBuf,
        host: DraftHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selector = selector(&self.opts, &start, &host, self.onboarding.pinned.contains(&key));
        if !self.onboarding.on || self.onboarding.cleared.contains(&(host.clone(), selector.clone())) {
            return self.start_draft(key, stamp, start, cwd, host, window, cx);
        }
        let Some(proxy) = self.host_for(&host, window, cx) else {
            if let Some(view) = self.sessions.get(&key).cloned() {
                view.update(cx, |v, _| v.check_on_attach());
            }
            return self.start_draft(key, stamp, start, cwd, host, window, cx);
        };
        let mut start = start;
        cx.spawn_in(window, async move |this, cx| {
            let reply = readiness(&proxy, selector.clone()).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                // Cancelled meanwhile: the message is already back.
                if this.starting.get(&key) != Some(&stamp) {
                    return;
                }
                let send = match reply {
                    Ok(r) => {
                        let can = r.can_send();
                        this.learned(key, host.clone(), selector, r, window, cx);
                        can
                    }
                    Err(why) if predates(&why) => true,
                    Err(why) => {
                        this.note = Some(format!("Not sent: cannot check that the model is ready: {why}").into());
                        false
                    }
                };
                if send {
                    if let Some(view) = this.sessions.get(&key).cloned() {
                        view.update(cx, |v, _| v.refresh_captured(&mut start));
                    }
                    return this.start_draft(key, stamp, start, cwd, host, window, cx);
                }
                this.starting.remove(&key);
                if let Some(view) = this.sessions.get(&key).cloned() {
                    view.update(cx, |v, cx| v.hold_draft(window, cx));
                }
                if this.onboarding.hosts.contains_key(&host) {
                    this.onboarding.blocked.insert(key);
                    this.focus_card(key, window, cx);
                }
                this.after_change(window, cx);
            });
        })
        .detach();
    }

    /// A first task on an agent that was not checked as a draft: asked of the agent's own host.
    pub(super) fn check_first(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.sessions.get(&key).cloned() else { return };
        let (proxy, selector, host) = {
            let v = view.read(cx);
            (v.host(), v.agent_model(), v.attached_host())
        };
        let Some(proxy) = proxy else {
            return view.update(cx, |v, cx| v.release_first(None, window, cx));
        };
        cx.spawn_in(window, async move |this, cx| {
            let reply = readiness(&proxy, selector.clone()).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if !view.read(cx).is_checking() {
                    return;
                }
                match reply {
                    Ok(r) => {
                        let can = r.can_send();
                        this.learned(key, host, selector, r.clone(), window, cx);
                        if can {
                            view.update(cx, |v, cx| v.release_first(Some(&r), window, cx));
                        } else {
                            view.update(cx, |v, cx| v.hold_first(Some(&r), window, cx));
                            this.focus_card(key, window, cx);
                        }
                    }
                    Err(why) if predates(&why) => view.update(cx, |v, cx| v.release_first(None, window, cx)),
                    Err(why) => {
                        this.note = Some(format!("Not sent: cannot check that the model is ready: {why}").into());
                        view.update(cx, |v, cx| v.hold_first(None, window, cx));
                    }
                }
                this.after_change(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn focus_card(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, host)) = self.draft_of(key, cx) else { return };
        self.onboarding.blocked.insert(key);
        let Some(card) = self.setup_card_of(key, &host, cx) else { return };
        let first = card.rows.iter().position(|r| !r.done).unwrap_or(0);
        self.onboarding.card = Some((key, first));
        self.take_setup_keys(window, cx);
        self.after_change(window, cx);
    }

    fn take_setup_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        install_keys(cx);
        let focus = self.onboarding.focus.get_or_insert_with(|| cx.focus_handle()).clone();
        window.focus(&focus, cx);
    }

    /// Whether the checklist or a sheet has the keys; `focus_now` puts them there.
    pub(super) fn setup_keys_focus(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(focus) = &self.onboarding.focus else { return false };
        if let Some(Open { sheet: Sheet::Model { filter, rows: Some(_), .. }, .. }) = &self.onboarding.open {
            let line = filter.read(cx).focus_handle(cx);
            if !line.is_focused(window) {
                window.focus(&line, cx);
            }
            return true;
        }
        if self.onboarding.open.is_some() {
            if !focus.is_focused(window) {
                window.focus(focus, cx);
            }
            return true;
        }
        // The checklist is no modal: once something else takes the keys, it has let them go.
        self.onboarding.card.is_some() && focus.is_focused(window)
    }

    pub(super) fn setup_sheet_open(&self) -> bool {
        self.onboarding.open.is_some()
    }

    /// Drops what belongs to drafts that are gone.
    pub(super) fn release_onboarding(&mut self, live: &BTreeSet<SessionKey>) {
        let o = &mut self.onboarding;
        o.open.take_if(|s| !live.contains(&s.session));
        o.card.take_if(|c| !live.contains(&c.0));
        o.signing_in.take_if(|s| !live.contains(&s.0));
        o.blocked.retain(|k| live.contains(k));
        o.pinned.retain(|k| live.contains(k));
    }

    fn leave_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.open = None;
        self.onboarding.card = None;
        window.focus(&self.focus, cx);
        self.after_change(window, cx);
        self.focus_default(window, cx);
    }

    pub(super) fn setup_step(&mut self, key: SessionKey, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, host)) = self.draft_of(key, cx) else { return };
        match step {
            Step::Place => {
                self.leave_setup(window, cx);
                if let Some(view) = self.sessions.get(&key).cloned() {
                    view.update(cx, |v, cx| v.open_host_menu(window, cx));
                }
            }
            Step::Permissions => {
                let saved = self.onboarding.hosts.get(&host).and_then(|r| r.saved_permission);
                let selected = saved.and_then(|m| MODES.iter().position(|x| *x == m)).unwrap_or(0);
                self.open_sheet(key, host, Sheet::Permissions, selected, window, cx);
            }
            Step::Model => self.open_model_sheet(key, host, false, window, cx),
            Step::Import | Step::Mcp => {
                let Some(found) = self.onboarding.found.get(&host) else { return };
                let on = vec![false; found.offers.len() + found.servers.len()];
                let selected = if step == Step::Mcp { found.offers.len() } else { 0 };
                self.open_sheet(key, host, Sheet::Import { on }, selected, window, cx);
            }
        }
    }

    fn open_sheet(
        &mut self,
        session: SessionKey,
        host: DraftHost,
        sheet: Sheet,
        selected: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.card = None;
        self.onboarding.open =
            Some(Open { session, host, sheet, selected, buttons: ButtonFocus::default(), status: None, busy: false });
        self.take_setup_keys(window, cx);
        self.after_change(window, cx);
    }

    fn open_model_sheet(
        &mut self,
        key: SessionKey,
        host: DraftHost,
        after_login: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t = self.theme.clone();
        let filter = cx.new(|cx| Line::new(&t, "Filter models", "", window, cx));
        let sub = cx.subscribe_in(&filter, window, |this, _, ev: &LineEvent, window, cx| match ev {
            LineEvent::Changed(_) => {
                if let Some(open) = &mut this.onboarding.open {
                    open.selected = 0;
                }
                cx.notify();
            }
            LineEvent::Enter => this.accept_sheet(window, cx),
        });
        self.open_sheet(key, host.clone(), Sheet::Model { rows: None, filter, _sub: sub }, 0, window, cx);
        let Some(proxy) = self.host_for(&host, window, cx) else { return };
        let default = self.onboarding.hosts.get(&host).and_then(|r| r.default_model.clone());
        cx.spawn_in(window, async move |this, cx| {
            let listed = list_models(&proxy).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                let Some(open) = &mut this.onboarding.open else { return };
                if open.session != key || open.host != host {
                    return;
                }
                let Sheet::Model { rows, .. } = &mut open.sheet else { return };
                match listed {
                    Ok(ids) if ids.is_empty() => {
                        if after_login {
                            // Closing sign-in without a usable model must not reopen it in a loop.
                            return this.leave_setup(window, cx);
                        }
                        return this.sign_in(window, cx);
                    }
                    Ok(ids) => {
                        // The default is the likely choice: an import may just have set it.
                        let base = default.as_deref().map(|d| mu_base::models::split_level(d).0);
                        open.selected = ids.iter().position(|i| Some(i) == base.as_ref()).unwrap_or(0);
                        *rows = Some(ids);
                    }
                    Err(why) => {
                        *rows = Some(Vec::new());
                        open.status = Some((true, why));
                    }
                }
                this.after_change(window, cx);
            });
        })
        .detach();
    }

    /// The model sheet's rows under its filter, the sign-in last.
    fn model_rows_shown(&self, cx: &App) -> Vec<String> {
        let Some(Open { sheet: Sheet::Model { rows: Some(rows), filter, .. }, .. }) = &self.onboarding.open else {
            return Vec::new();
        };
        let typed = filter.read(cx).text(cx).to_lowercase();
        let mut shown: Vec<String> = rows.iter().filter(|r| r.to_lowercase().contains(&typed)).cloned().collect();
        shown.push(SIGN_IN.into());
        shown
    }

    fn sheet_len(&self, cx: &App) -> usize {
        match self.onboarding.open.as_ref().map(|o| &o.sheet) {
            Some(Sheet::Permissions) => MODES.len(),
            Some(Sheet::Model { .. }) => self.model_rows_shown(cx).len(),
            Some(Sheet::Import { on }) => on.len(),
            None => 0,
        }
    }

    /// The buttons of the open sheet, leading first.
    fn sheet_buttons(&self, cx: &App) -> (&'static [&'static str], &'static str) {
        match self.onboarding.open.as_ref().map(|o| &o.sheet) {
            // A role alias cannot be the default: it is for this session only.
            Some(Sheet::Model { .. })
                if self
                    .onboarding
                    .open
                    .as_ref()
                    .is_some_and(|o| self.model_rows_shown(cx).get(o.selected).is_some_and(|m| m.starts_with('@'))) =>
            {
                (&["Cancel"], "This Session Only")
            }
            Some(Sheet::Model { .. }) => (&["Cancel", "This Session Only"], "Save as Default"),
            Some(Sheet::Import { .. }) => (&["Cancel"], "Import Selected"),
            _ => (&["Cancel"], "Save"),
        }
    }

    fn setup_key(&mut self, key: SetupKey, window: &mut Window, cx: &mut Context<Self>) {
        let motion = key.0;
        if let Some((session, at)) = self.onboarding.card {
            let Some((_, host)) = self.draft_of(session, cx) else { return };
            let Some(card) = self.setup_card_of(session, &host, cx) else { return self.leave_setup(window, cx) };
            let n = card.rows.len();
            match motion {
                Motion::Up | Motion::Previous => self.onboarding.card = Some((session, (at + n - 1) % n)),
                Motion::Down | Motion::Next => self.onboarding.card = Some((session, (at + 1) % n)),
                Motion::Accept | Motion::Toggle => {
                    if let Some(row) = card.rows.get(at) {
                        return self.setup_step(session, row.step, window, cx);
                    }
                }
                Motion::Dismiss => return self.leave_setup(window, cx),
            }
            return self.after_change(window, cx);
        }
        let n = self.sheet_len(cx);
        let (leading, _) = self.sheet_buttons(cx);
        let Some(open) = &mut self.onboarding.open else { return };
        match motion {
            Motion::Up | Motion::Down if n > 0 => {
                let step = if motion == Motion::Up { n - 1 } else { 1 };
                open.selected = (open.selected.min(n - 1) + step) % n;
            }
            Motion::Up | Motion::Down => {}
            Motion::Next => {
                open.buttons.step(1, leading.len() + 1);
            }
            Motion::Previous => {
                open.buttons.step(-1, leading.len() + 1);
            }
            Motion::Toggle => {
                if let Sheet::Import { on } = &mut open.sheet
                    && let Some(on) = on.get_mut(open.selected)
                {
                    *on = !*on;
                }
            }
            Motion::Accept => return self.accept_sheet(window, cx),
            Motion::Dismiss => return self.leave_setup(window, cx),
        }
        cx.notify();
    }

    /// Return: the active button, the primary one until Tab moves it.
    fn accept_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (leading, _) = self.sheet_buttons(cx);
        let Some(open) = &self.onboarding.open else { return };
        match open.buttons.active(leading.len() + 1) {
            Some(0) => self.leave_setup(window, cx),
            Some(i) if i < leading.len() => self.apply_sheet(false, window, cx),
            _ => self.apply_sheet(true, window, cx),
        }
    }

    fn click_sheet(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        match hit {
            Hit::Row(i) => {
                let Some(open) = &mut self.onboarding.open else { return };
                open.selected = i;
                match &mut open.sheet {
                    Sheet::Import { on } => {
                        if let Some(on) = on.get_mut(i) {
                            *on = !*on;
                        }
                    }
                    Sheet::Model { .. } => {
                        if self.model_rows_shown(cx).get(i).is_some_and(|r| r == SIGN_IN) {
                            return self.sign_in(window, cx);
                        }
                    }
                    Sheet::Permissions => {}
                }
                cx.notify();
            }
            Hit::Leading(0) => self.leave_setup(window, cx),
            Hit::Leading(_) => self.apply_sheet(false, window, cx),
            Hit::Primary => self.apply_sheet(true, window, cx),
        }
    }

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.onboarding.open.take() else { return };
        self.onboarding.signing_in = Some((open.session, open.host));
        self.start_setup(open.session, crate::setup::Start::Login, None, window, cx);
    }

    /// The setup panel closed: a sign-in the model sheet asked for goes back to the sheet.
    pub(super) fn after_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.open() {
            return;
        }
        if let Some((key, host)) = self.onboarding.signing_in.take() {
            self.open_model_sheet(key, host, true, window, cx);
        }
    }

    fn sheet_busy(&mut self, line: &str, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.onboarding.open {
            open.busy = true;
            open.status = Some((false, line.into()));
            cx.notify();
        }
    }

    fn sheet_failed(&mut self, why: String, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.onboarding.open {
            open.busy = false;
            open.status = Some((true, why));
            cx.notify();
        }
    }

    /// The primary button, or (`primary` false) the model sheet's `This Session Only`.
    fn apply_sheet(&mut self, primary: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.onboarding.open else { return };
        if open.busy {
            return;
        }
        let (key, host, selected) = (open.session, open.host.clone(), open.selected);
        let Some(proxy) = self.host_for(&host, window, cx) else {
            return self.sheet_failed("This host is not connected".into(), cx);
        };
        let Some(open) = &self.onboarding.open else { return };
        match &open.sheet {
            Sheet::Permissions => {
                let Some(mode) = MODES.get(selected).copied() else { return };
                self.sheet_busy("Saving…", cx);
                cx.spawn_in(window, async move |this, cx| {
                    let saved: Result<(), String> =
                        decode(proxy.call(PERMISSIONS_SET_MODE, encode(&SetMode { mode })).await);
                    ux::gone::update_in(&this, cx, |this, window, cx| match saved {
                        Ok(()) => {
                            if let Some(r) = this.onboarding.hosts.get_mut(&host) {
                                r.saved_permission = Some(mode);
                            }
                            if let Some(view) = this.sessions.get(&key).cloned() {
                                view.update(cx, |v, cx| v.save_permissions(mode, window, cx));
                            }
                            this.wrote(key, host, window, cx);
                        }
                        Err(why) => this.sheet_failed(format!("Could not save the choice: {why}"), cx),
                    });
                })
                .detach();
            }
            Sheet::Model { .. } => {
                let Some(model) = self.model_rows_shown(cx).get(selected).cloned() else { return };
                if model == SIGN_IN {
                    return self.sign_in(window, cx);
                }
                self.sheet_busy("Checking that the model is ready…", cx);
                cx.spawn_in(window, async move |this, cx| {
                    let mut done = match readiness(&proxy, Some(model.clone())).await {
                        Ok(r) => match r.model {
                            ModelReadiness::Blocked { message, .. } => Err(message),
                            _ => Ok(()),
                        },
                        Err(why) => Err(why),
                    };
                    if done.is_ok() && primary && !model.starts_with('@') {
                        let args = SetDefault { selector: model.clone() };
                        done = decode(proxy.call(SET_DEFAULT, encode(&args)).await);
                    }
                    ux::gone::update_in(&this, cx, |this, window, cx| match done {
                        Ok(()) => {
                            this.onboarding.pinned.insert(key);
                            if let Some(view) = this.sessions.get(&key).cloned() {
                                view.update(cx, |v, cx| v.set_draft_model(&model, window, cx));
                            }
                            this.wrote(key, host, window, cx);
                        }
                        Err(why) => this.sheet_failed(why, cx),
                    });
                })
                .detach();
            }
            Sheet::Import { on } => {
                let Some(found) = self.onboarding.found.get(&host) else { return };
                let n = found.offers.len();
                let sources: Vec<(String, Option<String>)> = found
                    .offers
                    .iter()
                    .zip(on)
                    .filter(|(_, on)| **on)
                    .map(|(o, _)| (o.source.clone(), o.preview.clone()))
                    .collect();
                let listing = found.mcp_preview.clone();
                let servers: Vec<(usize, String)> = found
                    .servers
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| on.get(n + i) == Some(&true))
                    .map(|(i, s)| (i, s.name.clone()))
                    .collect();
                if sources.is_empty() && servers.is_empty() {
                    return self.leave_setup(window, cx);
                }
                self.sheet_busy("Importing…", cx);
                cx.spawn_in(window, async move |this, cx| {
                    let mut failed = Vec::new();
                    // Only what was shown is copied: without its preview token, nothing is.
                    let unnamed = "the host did not name what it showed; review it again";
                    for (source, preview) in &sources {
                        let done: Result<Imported, String> = match preview.clone() {
                            Some(preview) => {
                                let args = ImportArgs::Previewed { source: source.clone(), preview };
                                decode(proxy.call(IMPORT_MODELS, encode(&args)).await)
                            }
                            None => Err(unnamed.into()),
                        };
                        match done {
                            Ok(done) => failed.extend(done.failed),
                            Err(why) => failed.push(format!("{source}: {why}")),
                        }
                    }
                    for (row, name) in &servers {
                        let done: Result<PathBuf, String> = match listing.clone() {
                            Some(preview) => {
                                let entry = NewEntry::Previewed { preview, row: *row };
                                let args = (Level::User, name.clone(), entry);
                                decode(proxy.call(MCP_ADD, encode(&args)).await)
                            }
                            None => Err(unnamed.into()),
                        };
                        if let Err(why) = done {
                            failed.push(format!("{name}: {why}"));
                        }
                    }
                    ux::gone::update_in(&this, cx, |this, window, cx| {
                        if let Some(found) = this.onboarding.found.get_mut(&host) {
                            found.imported |= !sources.is_empty();
                            found.mcp_added |= !servers.is_empty();
                        }
                        if !failed.is_empty() {
                            this.note = Some(format!("Not imported: {}", failed.join("; ")).into());
                        }
                        // An imported default model is the draft's.
                        this.adopt_default(key, host.clone(), window, cx);
                        this.wrote(key, host, window, cx);
                    });
                })
                .detach();
            }
        }
    }

    fn adopt_default(&mut self, key: SessionKey, host: DraftHost, window: &mut Window, cx: &mut Context<Self>) {
        let Some(proxy) = self.host_for(&host, window, cx) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let reply = readiness(&proxy, None).await;
            ux::gone::update_in(&this, cx, |this, window, cx| match reply {
                Ok(r) => {
                    if let Some(model) = r.default_model.clone()
                        && let Some(view) = this.sessions.get(&key).cloned()
                    {
                        view.update(cx, |v, cx| v.set_draft_model(&model, window, cx));
                    }
                    this.learned(key, host, None, r, window, cx);
                    this.after_change(window, cx);
                }
                Err(why) => {
                    this.note = Some(format!("Cannot check this host's setup: {why}").into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Something was saved on `host`: it is asked again, this machine's config is read again, and the sheet goes.
    fn wrote(&mut self, key: SessionKey, host: DraftHost, window: &mut Window, cx: &mut Context<Self>) {
        self.onboarding.cleared.retain(|(h, _)| *h != host);
        self.onboarding.models.remove(&(host.clone(), None));
        if host == DraftHost::Local {
            self.hub.update(cx, |h, cx| h.reload_config(cx));
        }
        self.check_host(key, host, window, cx);
        self.leave_setup(window, cx);
    }

    pub(super) fn render_onboarding(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focus = self.onboarding.focus.as_ref()?;
        if self.onboarding.open.is_none() && self.onboarding.card.is_none() {
            return None;
        }
        let root = div()
            .key_context("Onboarding")
            .track_focus(focus)
            .on_action(cx.listener(|this, key: &SetupKey, window, cx| this.setup_key(*key, window, cx)));
        let Some(open) = &self.onboarding.open else {
            return Some(root.absolute().size_0().into_any_element());
        };
        let c = self.view_ctx(true, false);
        let t = &self.theme;
        let weak: WeakEntity<Self> = cx.weak_entity();
        let click: setup::Click = Rc::new(move |hit, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |this, cx| this.click_sheet(hit, window, cx));
        });
        let mut body = setup::body();
        if let Some((error, line)) = &open.status {
            let (icon, color) = if *error { (Icon::CircleX, t.err) } else { (Icon::Loader, t.accent) };
            body = body.child(setup::status(t, icon, color, &Sentence::new(line)));
        }
        let title = match &open.sheet {
            Sheet::Permissions => {
                body = body.child(setup::note(
                    t,
                    "Reading project files never asks. Allow edits also covers web fetches. Saved for this profile on \
                     this host.",
                ));
                let rows = MODES.iter().enumerate().map(|(i, mode)| {
                    let (label, detail) = mode_title(*mode);
                    let row = setup::choice(t, i == open.selected, i == open.selected, label, detail);
                    setup::pressable(row, Hit::Row(i), Some(&click))
                });
                body = body.child(div().flex().flex_col().children(rows));
                "Permissions"
            }
            Sheet::Model { rows, filter, .. } => {
                if rows.is_none() {
                    body = body.child(setup::status(t, Icon::Loader, t.accent, &"Listing models…".into()));
                } else {
                    let shown = self.model_rows_shown(cx);
                    let at = open.selected.min(shown.len().saturating_sub(1));
                    let rows = shown.iter().enumerate().map(|(i, id)| {
                        let row = setup::choice(t, i == at, false, id, "");
                        setup::pressable(row, Hit::Row(i), Some(&click))
                    });
                    body = body.child(filter.clone()).child(
                        scroll_list("onboard-models", Some(at))
                            .min_h_0()
                            .max_h(pt(metrics::ROW_H * 8.0))
                            .children(rows),
                    );
                }
                "Choose a model"
            }
            Sheet::Import { on } => {
                let found = self.onboarding.found.get(&open.host)?;
                let toggle = |i: usize, title: String, detail: String| {
                    let label = div().flex().flex_col().min_w_0().child(title).child(meta(t).child(detail));
                    let row = form_row(t, label, switch(t, on.get(i) == Some(&true)))
                        .when(i == open.selected, |d| d.bg(t.fill));
                    setup::pressable(row, Hit::Row(i), Some(&click))
                };
                let n = found.offers.len();
                if n > 0 {
                    let rows = found
                        .offers
                        .iter()
                        .enumerate()
                        .map(|(i, o)| toggle(i, o.source.clone(), o.lines.join(" · ")))
                        .collect();
                    body = body.child(setup::section(
                        t,
                        "Model and effort (sign-ins are not copied)",
                        form_group(t, rows),
                    ));
                }
                if !found.servers.is_empty() {
                    let rows = found
                        .servers
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            let secrets = match s.secrets {
                                0 => String::new(),
                                1 => " · copies 1 credential value".into(),
                                n => format!(" · copies {n} credential values"),
                            };
                            toggle(n + i, s.name.clone(), format!("from {} · {}{secrets}", s.tool, s.target))
                        })
                        .collect();
                    body = body.child(setup::section(t, "MCP servers", form_group(t, rows)));
                }
                "Import settings"
            }
        };
        let (leading, primary) = self.sheet_buttons(cx);
        let body = body.child(setup::buttons(t, leading, Some(primary), open.buttons, Some(&click)));
        let host = match &open.host {
            DraftHost::Local => mu_common::host::name(),
            DraftHost::Remote(name) => name.clone(),
        };
        let common = Common { title: title.into(), host: Some(host), ..Common::default() };
        let view = ux::press::swallow_down(div()).child(setup::panel(&c, &common, body)).into_any_element();
        Some(root.absolute().inset_0().child(floating::layer(t, view)).into_any_element())
    }

    /// A draft's checklist as a host would answer it, and the sheet of `step` over it (the scenes).
    #[cfg(feature = "shots")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn scene_setup(
        &mut self,
        key: SessionKey,
        r: Readiness,
        offers: Vec<ImportOffer>,
        servers: Vec<FoundRow>,
        step: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = DraftHost::Local;
        self.onboarding.hosts.insert(host.clone(), r);
        self.onboarding.found.insert(host.clone(), Found { offers, servers, ..Found::default() });
        let card = self.setup_card_of(key, &host, cx);
        if let Some(view) = self.sessions.get(&key).cloned() {
            view.update(cx, |v, cx| v.set_setup_card(card, cx));
        }
        match step {
            Some(Step::Permissions) => self.open_sheet(key, host, Sheet::Permissions, 0, window, cx),
            Some(_) => self.setup_step(key, Step::Import, window, cx),
            None => {}
        }
    }

    /// The open sheet's title and rows (the tests).
    #[cfg(test)]
    pub(crate) fn setup_sheet(&self, cx: &App) -> Option<(&'static str, Vec<String>, bool)> {
        let open = self.onboarding.open.as_ref()?;
        let (title, rows, ready) = match &open.sheet {
            Sheet::Permissions => ("Permissions", MODES.iter().map(|m| mode_title(*m).0.to_string()).collect(), true),
            Sheet::Model { rows, .. } => ("Choose a model", self.model_rows_shown(cx), rows.is_some()),
            Sheet::Import { .. } => {
                let found = self.onboarding.found.get(&open.host)?;
                let rows = found.offers.iter().map(|o| o.source.clone());
                ("Import settings", rows.chain(found.servers.iter().map(|s| s.name.clone())).collect(), true)
            }
        };
        Some((title, rows, ready && !open.busy))
    }
}

async fn find(host: &HostProxy) -> Result<Found, String> {
    let args = ImportOffersArgs { include_runtimes: true };
    let offers: Vec<ImportOffer> = decode(host.call(IMPORT_OFFERS, encode(&args)).await)?;
    let servers: McpServers = decode(host.call(MCP_SERVERS, encode(&true)).await)?;
    Ok(Found { offers, servers: servers.found, mcp_preview: servers.preview, ..Found::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::host::models::{ModelKind, ModelRow};

    #[test]
    fn the_model_sheet_lists_set_roles_and_leaves_hidden_models_out() {
        let mut fast = mu_base::roles::unsaved("fast");
        fast.value = Some("a/one".into());
        let row = |id: &str| ModelRow { id: id.into(), kind: ModelKind::Listed };
        let rows = ModelRows {
            excluded: Some(vec!["a/one".into()]),
            roles: vec![fast, mu_base::roles::unsaved("slow")],
            rows: vec![row("a/one"), row("b/two")],
            ..ModelRows::default()
        };
        assert_eq!(model_ids(&rows), ["@fast", "b/two"]);
    }
}
