//! Pickers and overlays: opening each with its data, and carrying out what the user chose in them.

use super::child::ChildThen;
use super::*;
use crate::host::keys::KeyInfo;
use crate::host::models::{self as models_host, ModelKind, ModelRow, ModelRows, RoleTable};
use crate::host::models::{SET_MODEL_EXCLUDED, SetModelExcluded};
use crate::host::sessions::{self, Live, TailDelta};
use crate::keymap::{OVERLAY_MODEL_HIDE, OVERLAY_MODEL_SHOW_HIDDEN};
use crate::panels::doc_review::Tier;
use crate::panels::jobs_panel::{JobsPanel, Want};
use crate::panels::model_roles::RoleEditor;
use crate::panels::reply::ReplyPicker;
use crate::text::markdown;
use crate::widgets::overlay::{HiddenModels, LoginTarget, OverlayEvent};
use crate::widgets::picker::Picker;
use crate::widgets::select::{Hint, Item, Row, Select};
use crossterm::event::KeyEvent;
use mu_base::events::{Answer, AskQuestion};
use mu_base::model_config::RoleMeta;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_session::session::list::SessionInfo;
use mu_session::session::owner::Owner;
use tokio::sync::oneshot;

pub(super) use mu_front::time::ago;

/// The picker's rows for the host's model list: the label and what is said beside it, and the ids.
fn model_items(rows: Vec<ModelRow>) -> (Vec<Item>, Vec<String>) {
    let mut ids = Vec::with_capacity(rows.len());
    let items = rows
        .into_iter()
        .map(|m| {
            let detail = match &m.kind {
                ModelKind::Direct { provider, key } => key.map_or_else(
                    || chatgpt::native_label(provider).into(),
                    |k| crate::labels::key_state_word(k).to_string(),
                ),
                ModelKind::Gateway { native: Some(p), .. } => chatgpt::native_label(p).into(),
                ModelKind::Gateway { native: None, context_length } => {
                    context_length.map_or(String::new(), |c| format!("{}k ctx", c / 1000))
                }
                ModelKind::Runtime { runtime, detail } => {
                    if detail.is_empty() {
                        runtime.clone()
                    } else {
                        format!("{runtime} · {detail}")
                    }
                }
                ModelKind::Listed => "models.toml".into(),
            };
            ids.push(m.id.clone());
            Item { label: m.id, detail }
        })
        .collect();
    (items, ids)
}

impl App {
    pub(super) fn start_ask(&mut self, qs: Vec<AskQuestion>, reply: oneshot::Sender<Option<Vec<Answer>>>) {
        if qs.is_empty() {
            let _ = reply.send(Some(vec![]));
            return;
        }
        self.set_aside_approval();
        self.open_overlay(Overlay::new_ask_on(qs, reply, self.host.is_remote()));
    }

    /// Opens `ov`, or queues it behind a pending approval, ask or plan review so the dialog
    /// on screen is not replaced (and its reply is not dropped). One queued dialog per kind,
    /// except asks and reviews, which each keep a reply.
    pub(super) fn open_overlay(&mut self, ov: Overlay) {
        self.dialogs.open(ov);
    }

    /// Queues an approval and shows it unless another dialog is up.
    pub(super) fn start_approve(&mut self, request: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) {
        self.dialogs.start_approve(request, reply);
    }

    /// Closes the dialogs whose request is gone (answered on another client, or not asked again after a
    /// reconnect).
    pub(super) fn close_stale_dialogs(&mut self) {
        self.dialogs.close_stale();
    }

    /// Shows the next queued dialog once none is up: a queued picker, ask or review first, then
    /// the oldest approval (those whose turn is over are dropped).
    pub(super) fn open_next_dialog(&mut self) {
        self.dialogs.open_next();
        self.service_usage();
    }

    /// An approval on screen gives way to another dialog: it goes back to the front of the queue
    /// unanswered, so it reopens when that dialog closes.
    pub(super) fn set_aside_approval(&mut self) {
        self.dialogs.set_aside_approval();
    }

    /// Opens the session picker at once with the rows already known (cached gateway models,
    /// direct and custom ones, `models.toml`), then refreshes each source; see `fetch_models`.
    pub(super) fn request_models(&mut self) {
        self.flows.model_request_seq += 1;
        let request = self.flows.model_request_seq;
        let fx = self.flows.active.yield_screen();
        self.run_effects(fx);
        self.open_session_model_picker(request);
        self.fetch_models(request);
    }

    fn request_role_models(&mut self) {
        self.flows.model_request_seq += 1;
        let request = self.flows.model_request_seq;
        if let Some(Overlay::ModelRoles { st }) = &mut self.dialogs.shown {
            st.begin_models(request);
        } else {
            return;
        }
        self.show_role_models(request);
        self.fetch_models(request);
    }

    /// Fills the role editor's list for `request` once the host's rows arrive; nothing changes when
    /// the editor is no longer waiting for it.
    pub(super) fn show_role_models(&mut self, request: u64) {
        self.host_call(models_host::MODEL_ROWS, &(), move |app, r: Result<ModelRows, String>| {
            app.fill_role_models(request, r);
        });
    }

    /// False when the role editor is no longer waiting for `request`.
    fn fill_role_models(&mut self, request: u64, r: Result<ModelRows, String>) -> bool {
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                self.error(&format!("cannot list models: {e}"));
                return false;
            }
        };
        let (items, ids) = model_items(r.rows);
        match &mut self.dialogs.shown {
            Some(Overlay::ModelRoles { st }) => st.models_loaded(request, items, ids, r.error.as_deref()),
            _ => false,
        }
    }

    /// Refreshes what the pickers list, each source in its own call: the gateway, then every custom
    /// endpoint that discovers. Each answer rebuilds the rows for `request`, and a failure keeps
    /// the rows already listed.
    fn fetch_models(&mut self, request: u64) {
        self.host_call(models_host::REFRESH_SOURCES, &(), move |app, r: Result<Vec<String>, String>| {
            for source in r.unwrap_or_default() {
                app.host_call(models_host::REFRESH_SOURCE, &source, move |app, r: Result<Option<String>, String>| {
                    let diag = r.unwrap_or_else(|e| Some(format!("models were not refreshed: {e}")));
                    app.on_models_refreshed(request, diag);
                });
            }
        });
    }

    /// One source answered: the picker for `request` rebuilds its rows from what the host has now.
    pub(super) fn on_models_refreshed(&mut self, request: u64, diag: Option<String>) {
        self.host_call(models_host::MODEL_ROWS, &(), move |app, r: Result<ModelRows, String>| {
            let session =
                matches!(&app.dialogs.shown, Some(Overlay::Model { request: active, .. }) if *active == request);
            if session {
                app.fill_session_model_picker(request, r);
            } else if !app.fill_role_models(request, r) {
                return;
            }
            if let Some(d) = diag {
                app.notice(&d);
            }
        });
    }

    /// Lists the session's models for `request`. A rebuild keeps the search text and the
    /// highlighted row, or its position when that row is gone.
    pub(super) fn open_session_model_picker(&mut self, request: u64) {
        self.host_call(models_host::MODEL_ROWS, &(), move |app, r: Result<ModelRows, String>| {
            app.fill_session_model_picker(request, r);
        });
    }

    fn fill_session_model_picker(&mut self, request: u64, r: Result<ModelRows, String>) {
        let r = match r {
            Ok(r) => r,
            Err(e) => return self.error(&format!("cannot list models: {e}")),
        };
        let (filter, at, kept, shown) = match &mut self.dialogs.shown {
            Some(Overlay::Model { pick, hidden, .. }) => {
                let kept = pick.highlighted().cloned();
                let shown = hidden.as_ref().is_some_and(|h| h.shown);
                (std::mem::take(&mut pick.sel.filter), pick.sel.sel, kept, shown)
            }
            _ => Default::default(),
        };
        let hidden = r.excluded.map(|ids| HiddenModels { ids: ids.into_iter().collect(), shown });
        let mut models = r.rows;
        let mut count = 0;
        if let Some(h) = &hidden {
            count = models.iter().filter(|m| h.ids.contains(&m.id)).count();
            if !shown {
                models.retain(|m| !h.ids.contains(&m.id));
            }
        }
        let all_hidden = count > 0 && models.is_empty();
        let mut rows = Vec::new();
        let mut details = Vec::new();
        for role in r.roles {
            if role.value.is_none() {
                continue;
            }
            let id = format!("@{}", role.name);
            rows.push((Item { label: id.clone(), detail: role.row() }, id));
            details.push(Some(format!("{}\nEnter switches this session to it.", role.detail())));
        }
        let (mut concrete, concrete_ids) = model_items(models);
        if let Some(h) = &hidden {
            for item in &mut concrete {
                let excluded = h.ids.contains(&item.label);
                if excluded {
                    item.detail =
                        if item.detail.is_empty() { "hidden".into() } else { format!("hidden · {}", item.detail) };
                }
                details.push(excluded.then(|| item.label.clone()));
            }
        }
        rows.extend(concrete.into_iter().zip(concrete_ids));
        details.resize(rows.len(), None);
        let context = match r.error {
            Some(e) => e,
            None if all_hidden => {
                format!("All models are hidden; {} shows them", self.keys.label(&OVERLAY_MODEL_SHOW_HIDDEN))
            }
            None if rows.is_empty() => "No models available; use /login to configure a provider".into(),
            None => "Session-only model switch".into(),
        };
        let hint = hidden.as_ref().map(|_| {
            let hint =
                Hint::default().then_action(&OVERLAY_MODEL_HIDE, if shown { "hide/restore" } else { "hide model" });
            match (shown, count) {
                (true, _) => hint.then_action(&OVERLAY_MODEL_SHOW_HIDDEN, "visible only"),
                (false, 0) => hint,
                (false, n) => hint.then_action(&OVERLAY_MODEL_SHOW_HIDDEN, &format!("show hidden ({n})")),
            }
        });
        let kept = kept.and_then(|id| rows.iter().position(|(_, m)| *m == id));
        let mut pick = Picker::from_rows(rows, |items| {
            let sel = Select::new("Switch model (this session)", items).context(&context).details(details);
            let sel = sel.back_keys(true);
            match hint {
                Some(h) => sel.hint(h),
                None => sel,
            }
        });
        pick.sel.filter = filter;
        let visible = pick.sel.rows();
        pick.sel.sel = kept
            .and_then(|i| visible.iter().position(|r| *r == Row::Item(i)))
            .unwrap_or_else(|| at.min(visible.len().saturating_sub(1)));
        self.open_overlay(Overlay::Model { pick, request, hidden });
    }

    /// Hides `id` from the session picker or restores it, and rebuilds the picker if it is still up.
    fn set_model_excluded(&mut self, id: String, excluded: bool) {
        let Some(Overlay::Model { request, .. }) = &self.dialogs.shown else { return };
        let request = *request;
        if id.starts_with('@') {
            return self.notice("roles stay listed; only models can be hidden");
        }
        let args = SetModelExcluded { id: id.clone(), excluded };
        self.host_call(SET_MODEL_EXCLUDED, &args, move |app, r: Result<ModelRows, String>| match r {
            Ok(rows) => {
                if matches!(&app.dialogs.shown, Some(Overlay::Model { request: active, .. }) if *active == request) {
                    app.fill_session_model_picker(request, Ok(rows));
                }
            }
            Err(e) => {
                let verb = if excluded { "hide" } else { "restore" };
                app.error(&format!("could not {verb} {id}: {e}"));
            }
        });
    }

    pub(super) fn open_model_roles(&mut self, role: Option<String>) {
        self.host_call(models_host::ROLE_TABLE, &(), move |app, r: Result<RoleTable, String>| match r {
            Ok(t) => match RoleEditor::new(t.set, t.path, t.roles, role.as_deref()) {
                Ok(mut st) => {
                    st.set_failover_config(t.failover, t.wait_threshold);
                    st.set_persistent(t.persistent);
                    app.open_overlay(Overlay::ModelRoles { st: Box::new(st) });
                }
                Err(e) => app.error(&e),
            },
            Err(e) => app.error(&format!("cannot read the model roles: {e}")),
        });
    }

    /// Opens the picker at once with a loading row; the (capped, sorted) listing is read on a
    /// blocking thread and fills it in when it arrives.
    pub(super) fn open_session_picker(&mut self) {
        let items = vec![Item { label: "Loading…".into(), detail: String::new() }];
        let pick = Picker::placeholder(items, |items| Select::new("Resume session", items));
        self.open_overlay(Overlay::Session { pick });
        self.host_call(sessions::RECENT_SESSIONS, &(), |app, r: Result<Vec<SessionInfo>, String>| {
            app.with_archived(r.unwrap_or_default(), |app, list, archived| app.show_sessions(list, &archived))
        });
    }

    pub(super) fn show_sessions(&mut self, list: Vec<SessionInfo>, archived: &std::collections::HashSet<String>) {
        // Only fill in a picker that is still the loading one.
        if !matches!(&self.dialogs.shown, Some(Overlay::Session { pick }) if pick.is_empty()) {
            return;
        }
        if list.is_empty() {
            self.dialogs.shown = None;
            self.notice("no sessions for this directory");
            return;
        }
        let rows = list
            .into_iter()
            .map(|s| {
                let item = Item {
                    label: s.title.clone().unwrap_or_else(|| trunc(&s.first_prompt, 80)),
                    detail: match archived.contains(&mu_session::session::list::id_of(&s.path)) {
                        true => format!("{}{}", ago(s.modified), lifecycle::ARCHIVED_MARK),
                        false => ago(s.modified),
                    },
                };
                (item, s.path)
            })
            .collect();
        let pick = Picker::from_rows(rows, |items| Select::new("Resume session", items));
        self.open_overlay(Overlay::Session { pick });
    }

    /// The prompts that can be taken back and the replies that can be returned to, the newest
    /// first and selected.
    pub(super) fn show_rewind(&mut self, points: Vec<mu_base::events::RewindPoint>) {
        if points.is_empty() {
            return self.notice("no prompt or reply to go back to");
        }
        let total = points.len();
        let rows = points
            .into_iter()
            .rev()
            .enumerate()
            .map(|(n, p)| {
                let first = p.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
                let detail = if n == 0 { "last".to_string() } else { format!("{n} back") };
                let who = if p.reply { "agent" } else { "you" };
                (Item { label: format!("{who}: {}", trunc(first, 74)), detail }, p.id)
            })
            .collect();
        let title =
            format!("Rewind to before a prompt (you) or after a reply (agent) ({total}); files stay as they are");
        self.open_overlay(Overlay::Rewind { pick: Picker::from_rows(rows, |items| Select::new(&title, items)) });
    }

    pub(super) fn show_plans(&mut self, list: Vec<mu_base::events::PlanMeta>) {
        let deliver = std::mem::take(&mut self.flows.pick_deliver);
        if list.is_empty() {
            self.notice("no parked plans for this repository");
            return;
        }
        let rows = list
            .into_iter()
            .map(|m| {
                let mode = if m.mode == "plan" { String::new() } else { format!(" · {}", m.mode) };
                let item = Item {
                    label: m.title.clone(),
                    detail: format!("{} · {}{mode}", m.id, m.updated.get(..10).unwrap_or(&m.updated)),
                };
                (item, m.id)
            })
            .collect();
        let title = if deliver { "Deliver plan" } else { "Parked plans" };
        self.dialogs.shown =
            Some(Overlay::Plans { pick: Picker::from_rows(rows, |items| Select::new(title, items)), deliver });
    }

    /// Opens the reply picker on the newest reply, or says there is none.
    pub(super) fn open_reply(&mut self) {
        match ReplyPicker::open(self.agent.replies()) {
            Some(st) => self.open_overlay(Overlay::Reply { st: Box::new(st) }),
            None => self.notice("no reply to quote yet"),
        }
    }

    pub(super) fn open_copy_picker(&mut self) {
        let first = |s: &str| s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        let mut rows = Vec::new();
        for r in self.agent.replies().iter().rev().take(20) {
            let item = Item {
                label: format!("Reply: {}", trunc(&first(r), 60)),
                detail: format!("{} lines", r.lines().count()),
            };
            rows.push((item, r.clone()));
            for (lang, body) in markdown::code_blocks(r) {
                let lang = if lang.is_empty() { "text" } else { &lang };
                let item = Item {
                    label: format!("Code {lang}: {}", trunc(&first(&body), 50)),
                    detail: format!("{} lines", body.lines().count()),
                };
                rows.push((item, body));
            }
        }
        for c in self.agent.bash_cmds.iter().rev().take(10) {
            let item = Item {
                label: format!("Command: {}", trunc(&first(c), 60)),
                detail: format!("{} lines", c.lines().count()),
            };
            rows.push((item, c.clone()));
        }
        if rows.is_empty() {
            return self.notice("nothing to copy yet");
        }
        self.open_overlay(Overlay::Copy { pick: Picker::from_rows(rows, |items| Select::new("Copy", items)) });
    }

    /// `/open` with no path: files the agent touched or mentioned, newest first.
    pub(super) fn open_recent_picker(&mut self) {
        let rows: Vec<(Item, String)> = self
            .agent
            .recent_files
            .iter()
            .map(|p| (Item { label: p.clone(), detail: String::new() }, p.clone()))
            .collect();
        if rows.is_empty() {
            return self.notice("the agent has not touched or mentioned a file yet: /open <path>");
        }
        self.open_overlay(Overlay::Open { pick: Picker::from_rows(rows, |items| Select::new("Open a file", items)) });
    }

    /// The panel as this session sees it: its jobs, their output, and itself left out of the sessions.
    fn jobs_panel(&self) -> JobsPanel {
        JobsPanel::new(self.agent.jobs.clone())
            .with_outputs(self.agent.job_out.clone())
            .with_own_session(self.agent.status.session_path.as_ref().map(PathBuf::from))
            .with_home(&self.host.info().home)
    }

    /// Opens the jobs panel: on the Jobs tab, or on the Sessions tab when there are no jobs.
    pub(super) fn open_jobs(&mut self) {
        let mut panel = if self.agent.jobs.is_empty() { self.jobs_panel().on_sessions() } else { self.jobs_panel() };
        panel.poll();
        self.open_overlay(Overlay::Jobs { st: Box::new(panel) });
        self.service_panel();
    }

    pub(super) fn open_sessions(&mut self) {
        self.open_overlay(Overlay::Jobs { st: Box::new(self.jobs_panel().on_sessions()) });
        self.service_panel();
    }

    /// Makes the reads the open jobs panel waits for; each reply goes back into the panel.
    pub(super) fn service_panel(&mut self) {
        let Some(Overlay::Jobs { st }) = &mut self.dialogs.shown else { return };
        for want in st.take_wants() {
            match want {
                Want::Sessions(args) => {
                    self.host_call(sessions::LIVE_SESSIONS, &args, |app, r: Result<Live, String>| {
                        if let Some(Overlay::Jobs { st }) = &mut app.dialogs.shown {
                            st.on_live(r);
                        }
                        app.service_panel();
                    })
                }
                Want::Tail { target, args } => {
                    let path = args.path.clone();
                    self.host_call(sessions::TAIL_READ, &args, move |app, r: Result<TailDelta, String>| {
                        if let Some(Overlay::Jobs { st }) = &mut app.dialogs.shown {
                            st.on_tail(target, &path, r);
                        }
                    })
                }
            }
        }
    }

    /// Says what a panel action did, in the panel when it is open.
    fn panel_status(&mut self, msg: String) {
        match &mut self.dialogs.shown {
            Some(Overlay::Jobs { st }) => st.set_status(msg),
            _ => self.notice(&msg),
        }
    }

    /// Roles from `cycle_order` that can be switched to when implementing an approved plan; the
    /// plan review opens with them (none when the host cannot say).
    pub(super) fn with_plan_tiers(&mut self, then: impl FnOnce(&mut App, Vec<Tier>) + 'static) {
        self.host_call(models_host::PLAN_TIERS, &(), move |app, r: Result<Vec<Tier>, String>| {
            let (tiers, why) = mu_front::host::models::plan_tiers(r);
            if let Some(why) = why {
                app.error(&why);
            }
            then(app, tiers);
        });
    }

    pub(super) fn overlay_key(&mut self, k: KeyEvent) {
        let Some(ov) = self.dialogs.shown.take() else { return };
        let (rest, event) = ov.on_key(k, &self.keys);
        self.dialogs.shown = rest;
        if let Some(e) = event {
            self.on_overlay_event(e);
        }
        self.service_panel();
        self.open_next_dialog();
        self.onboarding_after_dialog();
    }

    fn save_role(&mut self, set: &str, role: &str, value: Option<&str>, meta: Option<&RoleMeta>, chain: Vec<String>) {
        let (set, role, value) = (set.to_string(), role.to_string(), value.map(String::from));
        let (args_set, args_role, model) = (set.clone(), role.clone(), value.clone());
        let done = move |app: &mut App, saved: Result<(), String>| match saved {
            Ok(()) => {
                app.reload_role_views();
                if value.is_some() {
                    app.notice(&format!("saved @{role} in set {set}"));
                } else {
                    app.notice(&format!("cleared @{role} in set {set}"));
                }
            }
            Err(e) => app.error(&format!("could not save @{role}: {e}")),
        };
        match meta {
            Some(meta) => {
                let args = models_host::EditCustomRoleWithFailover {
                    set: args_set,
                    role: args_role,
                    model,
                    meta: meta.clone(),
                    chain,
                };
                self.host_call(models_host::EDIT_CUSTOM_ROLE_WITH_FAILOVER, &args, done);
            }
            None => {
                let args = models_host::EditRoleWithFailover { set: args_set, role: args_role, model, chain };
                self.host_call(models_host::EDIT_ROLE_WITH_FAILOVER, &args, done);
            }
        }
    }

    fn delete_role(&mut self, set: &str, role: &str) {
        let args = models_host::EditCustomRoleWithFailover {
            set: set.to_string(),
            role: role.to_string(),
            model: None,
            meta: RoleMeta::default(),
            chain: Vec::new(),
        };
        let (set, role) = (set.to_string(), role.to_string());
        self.host_call(models_host::EDIT_CUSTOM_ROLE_WITH_FAILOVER, &args, move |app, r: Result<(), String>| match r {
            Ok(()) => {
                app.reload_role_views();
                app.notice(&format!("deleted @{role} from set {set}"));
            }
            Err(e) => app.error(&format!("could not delete @{role}: {e}")),
        });
    }

    /// Rebuilds what the role editor and the command list show from the config just written.
    fn reload_role_views(&mut self) {
        self.host_call(models_host::ROLE_TABLE, &(), |app, r: Result<RoleTable, String>| {
            match r {
                Ok(t) => {
                    if let Some(Overlay::ModelRoles { st }) = &mut app.dialogs.shown {
                        st.saved(t.set, t.roles);
                        st.set_failover_config(t.failover, t.wait_threshold);
                        st.set_persistent(t.persistent);
                    }
                }
                Err(e) => app.error(&format!("cannot read the model roles: {e}")),
            }
            app.refresh_commands();
        });
    }
    /// Carries out what the user chose in an overlay.
    pub(super) fn on_overlay_event(&mut self, e: OverlayEvent) {
        match e {
            // Attached, the agent says who answered first and every client prints it; this process
            // is the agent's own front end only when it is not.
            OverlayEvent::Answered(said) => {
                if !self.host.is_remote() {
                    self.on_agent(AgentEvent::Answered {
                        approval: said.approval,
                        summary: said.summary,
                        host: mu_common::host::name(),
                        answer: said.answer,
                    });
                }
            }
            OverlayEvent::OpenArtifact(artifact) => {
                let target = if artifact.is_url() {
                    Ok(artifact.target.clone())
                } else {
                    mu_front::open::resolve_for_open(&artifact.target).map(|p| p.to_string_lossy().into_owned())
                };
                match target {
                    Ok(target) if mu_provider::auth::chatgpt::browser::open_browser(&target) => {
                        self.notice(&format!("opened {}", artifact.name()));
                    }
                    Ok(_) => {
                        self.error(&format!("cannot start the system opener; the artifact is at {}", artifact.target))
                    }
                    Err(e) => self.error(&e),
                }
            }
            OverlayEvent::ModelSet(name) => self.switch_to(&name),
            OverlayEvent::ModelImport(Some(source)) => self.import_now(Some(&source)),
            OverlayEvent::ModelImport(None) => {}
            OverlayEvent::McpTrust(true, files) => self.trust_mcp_files(files),
            OverlayEvent::McpTrust(false, _) => {}
            OverlayEvent::ContextTrust(true, dirs) => self.trust_context_dirs(Some(dirs)),
            OverlayEvent::ContextTrust(false, _) => {}
            OverlayEvent::MoveSession { request, path, cwd } => self.confirm_move(request, &path, &cwd),
            OverlayEvent::SetModel(id) if self.onboarding_setting_up() => self.setup_model_chosen(id),
            OverlayEvent::Onboarding(pick) => self.on_setup_pick(pick),
            OverlayEvent::SetModel(id) => {
                if self.agent.running {
                    self.notice(&format!("switching to {id} at the next step"));
                }
                self.send(Command::SetModel(id));
            }
            OverlayEvent::SetModelExcluded { id, excluded } => self.set_model_excluded(id, excluded),
            OverlayEvent::ReloadModels(request) => self.on_models_refreshed(request, None),
            OverlayEvent::LoadRoleModels => self.request_role_models(),
            OverlayEvent::SaveThreshold { threshold } => {
                self.flows.model_request_seq += 1;
                let request = self.flows.model_request_seq;
                if let Some(Overlay::ModelRoles { st }) = &mut self.dialogs.shown {
                    st.begin_threshold_save(request);
                }
                let saved_threshold = threshold.clone();
                self.host_call(
                    models_host::EDIT_FAILOVER_THRESHOLD,
                    &threshold,
                    move |app, result: Result<(), String>| match result {
                        Ok(()) => {
                            if let Some(Overlay::ModelRoles { st }) = &mut app.dialogs.shown {
                                st.saved_threshold(request, saved_threshold);
                            }
                            app.notice("saved rate-limit wait threshold");
                        }
                        Err(e) => app.error(&format!("could not save rate-limit wait threshold: {e}")),
                    },
                );
            }
            OverlayEvent::SaveRole { set, role, value, meta, chain } => {
                self.save_role(&set, &role, value.as_deref(), meta.as_ref(), chain)
            }
            OverlayEvent::DeleteRole { set, role } => self.delete_role(&set, &role),
            OverlayEvent::Login(LoginTarget::ChatGpt) => self.chatgpt_row(),
            OverlayEvent::Login(LoginTarget::Gateway(id)) => self.start_gateway_login(id),
            OverlayEvent::Login(LoginTarget::ClaudeCode) => self.claude_code_login(),
            OverlayEvent::Login(LoginTarget::Setup) => self.start_dependency_setup(),
            OverlayEvent::Login(LoginTarget::Antigravity) => self.antigravity_login(),
            OverlayEvent::Login(LoginTarget::Codex) => self.codex_login(),
            OverlayEvent::Login(LoginTarget::CustomProvider(None)) => self.start_custom_wizard(),
            OverlayEvent::Login(LoginTarget::CustomProvider(Some(id))) => self.start_custom_edit(&id),
            OverlayEvent::Login(LoginTarget::ApiKey(id)) => {
                self.host_call(host::keys::KEY_TARGET, &id, |app, r: Result<Option<KeyInfo>, String>| match r {
                    Ok(Some(target)) => app.begin_key(target),
                    Ok(None) => {}
                    Err(e) => app.error(&e),
                })
            }
            OverlayEvent::Key { provider, choice } => self.on_key_choice(&provider, choice),
            OverlayEvent::Logout(provider) => self.logout(&provider),
            OverlayEvent::Mcp(pick, row) => self.on_mcp_pick(pick, row),
            OverlayEvent::Web(row) => self.on_web_pick(row),
            OverlayEvent::Dependency(row, confirming) => {
                if let Some(flow) = self.flows.dependencies.as_mut() {
                    let fx = if confirming { flow.confirmed(row == Some(1)) } else { flow.pick(row) };
                    self.run_dependency_wants(fx);
                }
            }
            OverlayEvent::Custom(pick) => self.on_custom_pick(pick),
            OverlayEvent::Copy(t) => self.copy_text(t, "nothing to copy"),
            OverlayEvent::Open(path) => self.open_cmd(&path),
            OverlayEvent::OpenPorts { job, ports } => self.open_ports(job, ports),
            OverlayEvent::Quote(q) => self.prompt.composer.append_quotes(&q),
            OverlayEvent::Resume(p) => {
                let claim_now = std::mem::take(&mut self.startup_pick);
                let path = p.clone();
                self.host_call(sessions::SESSION_OWNER, &p, move |app, r: Result<Owner, String>| {
                    match r {
                        // A live `-p` run is stopped first, as `mu --resume` does outside the TUI.
                        Ok(Owner::Live { print_run: true, .. }) => app.take_session(path),
                        Ok(Owner::Free) if !claim_now && app.reads_cold(&path) => app.open_cold(path),
                        _ => app.resume(path),
                    }
                });
            }
            OverlayEvent::Rewind(id) => self.send(Command::Rewind(id)),
            OverlayEvent::CopyDoc(text) => self.copy_async(text, "plan copied".into()),
            OverlayEvent::EditDoc(file) => self.edit_host_file(file, false, "plan", ChildThen::DocEdit),
            OverlayEvent::ReviewCancelled { cancel_turn, notice } => {
                if cancel_turn {
                    self.send(Command::Cancel);
                }
                self.notice(&notice);
            }
            OverlayEvent::OpenPlan(id) => self.send(Command::OpenPlan(id)),
            OverlayEvent::DeliverPlan(id) => {
                if self.onboarding_gate(format!("/deliver {id}")) {
                    self.send(Command::Deliver(id));
                }
            }
            OverlayEvent::KillJobs(id) => self.send(Command::KillJobs(id)),
            OverlayEvent::NotifySession { session, text } => {
                let id = mu_session::session::list::id_of(&session);
                self.host_call(
                    sessions::SEND_MESSAGE,
                    &sessions::MessageArgs { session, text },
                    move |app, r: Result<String, String>| {
                        let msg = match r {
                            Ok(line) => format!("message to {id}: {line}"),
                            Err(e) => format!("message not sent: {e}"),
                        };
                        app.panel_status(msg);
                    },
                );
            }
            OverlayEvent::StopSession { session, pid, started, kind } => {
                self.host_call(
                    sessions::STOP_SESSION,
                    &sessions::StopArgs { session, pid, started, kind },
                    |app, r: Result<String, String>| {
                        let msg = match r {
                            Ok(m) => m,
                            Err(e) => format!("not stopped: {e}"),
                        };
                        app.panel_status(msg);
                    },
                );
            }
            OverlayEvent::TerminateSession { session, pid, started } => {
                self.host_call(
                    sessions::TERMINATE_SESSION,
                    &sessions::TerminateArgs { session, pid, started },
                    |app, r: Result<String, String>| {
                        let msg = match r {
                            Ok(m) => m,
                            Err(e) => format!("not terminated: {e}"),
                        };
                        app.panel_status(msg);
                    },
                );
            }
            OverlayEvent::RemoteAction { host, id, action, text } => {
                self.host_call(
                    sessions::REMOTE_ACTION,
                    &sessions::RemoteActionArgs { host: host.clone(), id: id.clone(), action: action.into(), text },
                    move |app, r: Result<String, String>| {
                        let msg = match r {
                            Ok(line) => format!("{action} {id} on {host}: {line}"),
                            Err(e) => format!("{action} failed for {id} on {host}: {e}"),
                        };
                        app.panel_status(msg);
                    },
                );
            }
            OverlayEvent::SetTheme(source) => self.apply_theme(&source),
            OverlayEvent::MemoryOpen(path) => self.open_memory_file(path),
            OverlayEvent::MemoryHistory => self.open_memory_history(),
            OverlayEvent::MemoryShow(sha) => self.show_memory_commit(sha),
            OverlayEvent::MemoryRevert(sha) => self.revert_memory_commit(sha),
            OverlayEvent::TakeSession(path) => self.take_session(path),
            OverlayEvent::AttachSession(target) => self.attach_session(target),
        }
    }
}

#[cfg(test)]
mod session_tests {
    use super::super::keys::tests::{in_local, test_app, test_app_with_commands, transcript_text};
    use super::*;
    use crate::host::local::LocalHost;
    use crate::host::sessions::Exists;
    use crate::host::{self, Deferred, Host, HostInfo, Pushed, decode, encode};
    use crate::text::line::line_text;
    use crate::widgets::overlay::OverlayEvent;
    use crossterm::event::KeyCode;
    use mu_base::events::{JobKind, SubagentState, SubagentStatus};
    use mu_session::session::owner::LiveSession;
    use mu_session::session::runs::SessionSource;
    use mu_testutil::key;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    /// A session file with a header, one prompt and a reply that cost `cost`.
    fn session_file(dir: &std::path::Path, name: &str, cwd: &std::path::Path, prompt: &str, cost: f64) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(format!("2026-01-01T00-00-00-000Z_{name}.jsonl"));
        let header = serde_json::json!({"type":"session","version":3,"id":name,"timestamp":"t","cwd":cwd});
        let user = serde_json::json!({"type":"message","id":"u","parentId":null,
            "message":{"role":"user","content":prompt,"timestamp":1}});
        let reply = serde_json::json!({"type":"message","id":"a","parentId":"u","message":{"role":"assistant",
            "content":[{"type":"text","text":"On it."}],"api":"a","provider":"p","model":"m",
            "usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"totalTokens":0,"cost":{"total":cost}},
            "stopReason":"stop","timestamp":2}});
        std::fs::write(&path, format!("{header}\n{user}\n{reply}\n")).unwrap();
        path
    }

    fn fresh_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("mu-sessions-ui-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An app whose host answers at once, or later (`deferred`); its UI messages come out of the receiver.
    fn app_with(deferred: bool, cwd: PathBuf) -> (App, UnboundedReceiver<UiMsg>, UnboundedReceiver<Command>) {
        let (mut app, commands) = test_app_with_commands(std::env::temp_dir().join("mu-unused-history.jsonl"));
        app.cwd = cwd.clone();
        let local = LocalHost::new(app.services.providers.clone(), app.ctx.clone(), app.plugins.clone(), cwd);
        app.host = if deferred { Rc::new(Deferred(local)) } else { Rc::new(local) };
        let (ui_tx, ui_rx) = unbounded_channel();
        app.ui_tx = ui_tx;
        (app, ui_rx, commands)
    }

    /// Handles UI messages until `done` holds.
    async fn pump(app: &mut App, rx: &mut UnboundedReceiver<UiMsg>, mut done: impl FnMut(&mut App) -> bool) {
        let wait = async {
            while !done(app) {
                let Some(m) = rx.recv().await else { return };
                app.on_ui(m);
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), wait).await.expect("the reply never came");
    }

    fn panel_text(app: &mut App) -> String {
        match &mut app.dialogs.shown {
            Some(Overlay::Jobs { st }) => st
                .render(120, 20, std::time::SystemTime::now(), &app.keys)
                .0
                .iter()
                .map(line_text)
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }

    struct Fixed(Vec<LiveSession>);

    impl SessionSource for Fixed {
        fn live_sessions(&self) -> Vec<LiveSession> {
            self.0.clone()
        }
    }

    fn live(path: &std::path::Path, kind: &str) -> LiveSession {
        LiveSession {
            path: path.to_path_buf(),
            pid: 4242,
            print_run: kind == "print",
            inbox: kind == "tui",
            started: "2026-01-01T00:00:00Z".into(),
            kind: Some(kind.into()),
            agent: None,
            cwd: Some(PathBuf::from("/work/other")),
            parent: None,
            abort: false,
            waiting: false,
            locked: false,
            clients: Vec::new(),
            running: false,
            client: None,
        }
    }

    fn serve_runs(lives: Vec<LiveSession>) {
        host::sessions::TEST_SOURCE.with(|s| *s.borrow_mut() = Some(Rc::new(Fixed(lives))));
    }

    #[test]
    fn the_resume_picker_lists_this_directorys_sessions_with_either_host() {
        mu_testutil::home();
        for deferred in [false, true] {
            let cwd = fresh_dir();
            let (mut app, mut rx, _cmds) = app_with(deferred, cwd.clone());
            in_local(async {
                app.open_session_picker();
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("no sessions for this directory")).await;
                assert!(app.dialogs.shown.is_none(), "{deferred}");
            });
            session_file(&mu_common::paths::session_dir(&cwd), "abc", &cwd, "Fix the flaky test", 0.5);
            in_local(async {
                app.open_session_picker();
                pump(
                    &mut app,
                    &mut rx,
                    |a| matches!(&a.dialogs.shown, Some(Overlay::Session { pick }) if !pick.is_empty()),
                )
                .await;
                let Some(Overlay::Session { pick }) = &app.dialogs.shown else { panic!("no picker") };
                assert_eq!(pick.values().len(), 1, "{deferred}");
            });
        }
    }

    #[test]
    fn resuming_a_dormant_session_reads_it_without_asking_the_agent() {
        mu_testutil::home();
        for deferred in [false, true] {
            let cwd = fresh_dir();
            let path = session_file(&cwd, "free", &cwd, "an old question", 0.0);
            let (mut app, mut rx, mut cmds) = app_with(deferred, cwd);
            in_local(async {
                app.on_overlay_event(OverlayEvent::Resume(path.clone()));
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("send a message to continue")).await;
            });
            assert!(transcript_text(&app).contains("an old question"), "{deferred}");
            assert!(cmds.try_recv().is_err(), "{deferred}");
        }
    }

    #[test]
    fn the_start_up_picker_takes_the_session_it_picks() {
        mu_testutil::home();
        let cwd = fresh_dir();
        let path = session_file(&cwd, "free", &cwd, "hi", 0.0);
        let (mut app, _rx, mut cmds) = app_with(false, cwd);
        app.startup_pick = true;
        app.on_overlay_event(OverlayEvent::Resume(path.clone()));
        assert!(matches!(cmds.try_recv(), Ok(Command::Resume(p)) if p == path));
    }

    #[test]
    fn the_start_up_picks_context_limit_follows_its_resume_once() {
        let cwd = fresh_dir();
        let path = session_file(&cwd, "free", &cwd, "hi", 0.0);
        let (mut app, _rx, mut cmds) = app_with(false, cwd);
        app.startup_pick = true;
        app.pick_context_limit = Some(true);
        app.on_overlay_event(OverlayEvent::Resume(path.clone()));
        assert!(matches!(cmds.try_recv(), Ok(Command::Resume(p)) if p == path));
        assert!(matches!(cmds.try_recv(), Ok(Command::SetContextLimit(true))));
        app.resume(path);
        assert!(matches!(cmds.try_recv(), Ok(Command::Resume(_))));
        assert!(cmds.try_recv().is_err());
    }

    #[test]
    fn the_exit_hint_asks_the_host_whether_the_session_file_exists() {
        for deferred in [false, true] {
            let cwd = fresh_dir();
            let path = session_file(&cwd, "here", &cwd, "hi", 0.0);
            let (app, _rx, _cmds) = app_with(deferred, cwd.clone());
            in_local(async {
                let r: Exists = host::call(app.host.as_ref(), host::sessions::SESSION_EXISTS, &path).await.unwrap();
                assert!(r.exists, "{deferred}");
                let gone = cwd.join("no.jsonl");
                let r: Exists = host::call(app.host.as_ref(), host::sessions::SESSION_EXISTS, &gone).await.unwrap();
                assert!(!r.exists, "{deferred}");
            });
        }
    }

    #[test]
    fn the_sessions_tab_shows_titles_and_costs_with_either_host() {
        mu_testutil::home();
        for deferred in [false, true] {
            let dir = fresh_dir();
            let path = session_file(&dir, "other", &dir, "Fix the flaky test", 0.5);
            serve_runs(vec![live(&path, "print")]);
            let (mut app, mut rx, _cmds) = app_with(deferred, dir);
            in_local(async {
                app.open_sessions();
                pump(&mut app, &mut rx, |a| {
                    let t = panel_text(a);
                    t.contains("Fix the flaky test") && t.contains("$0.50")
                })
                .await;
                assert!(panel_text(&mut app).contains("sessions · 1 live"), "{deferred}");
            });
        }
    }

    #[test]
    fn a_job_transcript_opens_and_costs_come_through_either_host() {
        mu_testutil::home();
        for deferred in [false, true] {
            let dir = fresh_dir();
            let path = session_file(&dir, "kid", &dir, "Find the bug", 0.5);
            let job = SubagentStatus {
                name: "scout-1".into(),
                agent: "scout".into(),
                tools: 1,
                last: String::new(),
                state: SubagentState::Running,
                kind: JobKind::Subagent,
                cwd: dir.clone(),
                task: "look".into(),
                started: std::time::SystemTime::now(),
                ended: None,
                delivered: false,
                note: None,
                session: Some(path),
                model: None,
                ports: Vec::new(),
                call: None,
                result_line: None,
            };
            let (mut app, mut rx, _cmds) = app_with(deferred, dir);
            app.agent.jobs = vec![job];
            in_local(async {
                app.open_jobs();
                pump(&mut app, &mut rx, |a| panel_text(a).contains("$0.50")).await;
                app.overlay_key(key(KeyCode::Enter));
                pump(&mut app, &mut rx, |a| {
                    let t = panel_text(a);
                    t.contains("Find the bug") && t.contains("On it.")
                })
                .await;
            });
        }
    }

    /// A host that lists two models, with an assigned role if `roles`, and keeps the hidden ids.
    struct ModelHost {
        info: HostInfo,
        excluded: Excluded,
        roles: bool,
        fail_writes: bool,
    }

    impl ModelHost {
        fn rows(&self) -> serde_json::Value {
            let mut role = mu_base::roles::unsaved("fast");
            role.value = Some("a/one".into());
            let row = |id: &str| ModelRow { id: id.into(), kind: ModelKind::Listed };
            encode(&ModelRows {
                roles: if self.roles { vec![role] } else { Vec::new() },
                rows: vec![row("a/one"), row("b/two")],
                excluded: self.excluded.borrow().clone(),
                ..Default::default()
            })
        }
    }

    impl Host for ModelHost {
        fn info(&self) -> &HostInfo {
            &self.info
        }

        fn call(&self, name: &str, args: serde_json::Value) -> host::Answer {
            host::Answer::Ready(match name {
                models_host::MODEL_ROWS => Ok(self.rows()),
                models_host::REFRESH_SOURCES => Ok(serde_json::json!([])),
                SET_MODEL_EXCLUDED if self.fail_writes => Err("disk full".into()),
                SET_MODEL_EXCLUDED => {
                    let set: SetModelExcluded = decode(Ok(args)).unwrap();
                    let mut excluded = self.excluded.borrow_mut();
                    let ids = excluded.as_mut().unwrap();
                    ids.retain(|id| *id != set.id);
                    if set.excluded {
                        ids.push(set.id);
                    }
                    drop(excluded);
                    Ok(self.rows())
                }
                _ => Err(format!("unexpected call {name}")),
            })
        }

        fn pushed(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<Pushed>> {
            None
        }
    }

    type Excluded = std::rc::Rc<std::cell::RefCell<Option<Vec<String>>>>;

    fn model_picker(excluded: Option<&[&str]>, roles: bool, fail_writes: bool) -> (App, Excluded) {
        let mut app = test_app(fresh_dir().join("history.jsonl"));
        let excluded: Excluded =
            std::rc::Rc::new(std::cell::RefCell::new(excluded.map(|e| e.iter().map(|s| s.to_string()).collect())));
        app.host =
            std::rc::Rc::new(ModelHost { info: HostInfo::default(), excluded: excluded.clone(), roles, fail_writes });
        app.request_models();
        (app, excluded)
    }

    fn screen(app: &mut App) -> String {
        let Some(ov) = &mut app.dialogs.shown else { panic!("no picker") };
        let lines = ov.render(80, 30, 0, &app.keys).0;
        let text: Vec<String> = lines.iter().map(|l| crate::text::line::line_text(l).trim_end().to_string()).collect();
        text.join("\n")
    }

    fn hide_key(app: &mut App) {
        app.overlay_key(mu_testutil::key_mods(KeyCode::Char('x'), crossterm::event::KeyModifiers::CONTROL));
    }

    fn highlighted(app: &App) -> Option<&str> {
        let Some(Overlay::Model { pick, .. }) = &app.dialogs.shown else { panic!("no picker") };
        pick.highlighted().map(String::as_str)
    }

    #[test]
    fn model_exclusions_hide_and_restore_while_roles_stay() {
        let (mut app, excluded) = model_picker(Some(&[]), true, false);
        assert!(screen(&mut app).contains("Ctrl+X hide"));
        hide_key(&mut app);
        assert_eq!(excluded.borrow().as_deref(), Some(&[][..]), "a role row is not hidden");

        app.overlay_key(key(KeyCode::Down));
        hide_key(&mut app);
        assert_eq!(excluded.borrow().as_deref(), Some(&["a/one".to_string()][..]));
        assert_eq!(highlighted(&app), Some("b/two"), "the highlight stays in place");
        let drawn = screen(&mut app);
        let Some(Overlay::Model { pick, .. }) = &app.dialogs.shown else { panic!("no picker") };
        assert_eq!(pick.values(), ["@fast", "b/two"]);
        assert!(drawn.contains("Ctrl+X hide model · Tab show hidden (1)"), "{drawn}");

        for c in "models.toml".chars() {
            app.overlay_key(key(KeyCode::Char(c)));
        }
        app.overlay_key(key(KeyCode::Tab));
        let drawn = screen(&mut app);
        assert!(drawn.contains("a/one  hidden"), "{drawn}");
        assert!(drawn.contains("Ctrl+X hide/restore · Tab visible only"), "{drawn}");
        app.overlay_key(key(KeyCode::Up));
        assert_eq!(highlighted(&app), Some("a/one"));
        hide_key(&mut app);
        assert_eq!(excluded.borrow().as_deref(), Some(&[][..]));
        assert!(screen(&mut app).contains("a/one  models.toml"));
    }

    #[test]
    fn model_exclusions_restore_when_all_are_hidden_and_keep_the_search() {
        let (mut app, excluded) = model_picker(Some(&["a/one", "b/two"]), false, false);
        let drawn = screen(&mut app);
        assert!(drawn.contains("All models are hidden; Tab shows them"), "{drawn}");
        assert!(drawn.contains("Tab show hidden (2)"), "{drawn}");

        app.overlay_key(key(KeyCode::Tab));
        for c in "two".chars() {
            app.overlay_key(key(KeyCode::Char(c)));
        }
        hide_key(&mut app);
        assert_eq!(excluded.borrow().as_deref(), Some(&["a/one".to_string()][..]));
        let request = app.flows.model_request_seq;
        app.on_models_refreshed(request, None);
        assert_eq!(highlighted(&app), Some("b/two"));
        let drawn = screen(&mut app);
        assert!(drawn.contains("› two") && !drawn.contains("a/one"), "{drawn}");
    }

    #[test]
    fn model_exclusions_report_a_failed_write_and_are_absent_on_an_old_host() {
        let (mut app, _) = model_picker(Some(&[]), false, true);
        hide_key(&mut app);
        let said = transcript_text(&app);
        assert!(said.contains("could not hide a/one: disk full"), "{said}");
        assert_eq!(highlighted(&app), Some("a/one"));

        let (mut app, _) = model_picker(None, false, true);
        hide_key(&mut app);
        app.overlay_key(key(KeyCode::Tab));
        let drawn = screen(&mut app);
        assert!(!drawn.contains("Ctrl+X") && drawn.contains("a/one"), "{drawn}");
        assert!(!transcript_text(&app).contains("could not"));
    }

    #[test]
    fn messages_stops_and_terminations_report_what_the_host_did() {
        mu_testutil::home();
        for deferred in [false, true] {
            let dir = fresh_dir();
            let path = session_file(&dir, "other", &dir, "hi", 0.0);
            serve_runs(vec![live(&path, "tui")]);
            let (mut app, mut rx, _cmds) = app_with(deferred, dir);
            in_local(async {
                app.open_sessions();
                app.on_overlay_event(OverlayEvent::NotifySession { session: path.clone(), text: "hello".into() });
                pump(&mut app, &mut rx, |a| panel_text(a).contains("message to other: queued")).await;
                let (session, started) = (path.clone(), "x".to_string());
                app.on_overlay_event(OverlayEvent::StopSession {
                    session: session.clone(),
                    pid: 4242,
                    started: started.clone(),
                    kind: "print".into(),
                });
                pump(&mut app, &mut rx, |a| panel_text(a).contains("not stopped:")).await;
                app.on_overlay_event(OverlayEvent::TerminateSession { session, pid: 4242, started });
                pump(&mut app, &mut rx, |a| panel_text(a).contains("not terminated:")).await;
            });
        }
    }

    #[test]
    fn agents_lists_the_agents_here_and_acts_on_one_with_either_host() {
        mu_testutil::home();
        for deferred in [false, true] {
            let dir = fresh_dir();
            let path = session_file(&dir, "other", &dir, "hi", 0.0);
            serve_runs(vec![live(&path, "agent"), live(&session_file(&dir, "tui1", &dir, "hi", 0.0), "tui")]);
            let (mut app, mut rx, _cmds) = app_with(deferred, dir);
            in_local(async {
                app.agents_cmd("");
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("here  other  ")).await;
                let t = transcript_text(&app);
                assert!(t.contains("[stop cancel notify attach]") && !t.contains("tui1"), "{deferred}: {t}");
                app.agents_cmd("stop oth");
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("not terminated:")).await;
                app.agents_cmd("stop zz");
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("no agent matches zz")).await;
                app.agents_cmd("nosuch");
                app.agents_cmd("notify other");
                let t = transcript_text(&app);
                assert!(t.contains("usage: /agents [stop|cancel|notify|attach <id> [text]]"), "{deferred}: {t}");
                assert!(t.contains("usage: /agents notify <id> <text>"), "{deferred}: {t}");
            });
        }
    }

    #[test]
    fn typing_agents_asks_once_for_the_agents_and_offers_their_ids_with_context() {
        use crate::widgets::complete::Entry;
        mu_testutil::home();
        for deferred in [false, true] {
            let dir = fresh_dir();
            let path = session_file(&dir, "other", &dir, "hi", 0.0);
            serve_runs(vec![live(&path, "agent"), live(&session_file(&dir, "tui1", &dir, "hi", 0.0), "tui")]);
            let (mut app, mut rx, _cmds) = app_with(deferred, dir.clone());
            let entry = |name: &str| Entry {
                name: name.into(),
                desc: String::new(),
                needs_arg: false,
                args: vec!["stop".into()],
                arg_descs: vec![],
                paths: false,
                sub: vec![],
            };
            app.prompt.commands = vec![entry("agents"), entry("remote")];
            in_local(async {
                app.prompt.composer.set_text("/remote ");
                app.request_agents();
                assert!(app.prompt.agents_asked.is_some());
                pump(&mut app, &mut rx, |a| !a.prompt.agents_busy).await;
                let sub = |app: &App, cmd: usize| app.prompt.commands[cmd].sub.clone();
                let agents = sub(&app, 0);
                let stop = agents.iter().find(|s| s.arg == "stop").unwrap();
                assert_eq!(stop.items, ["other"], "{deferred}: only agents, not the tui");
                assert!(stop.descs[0].starts_with("here · "), "{deferred}: {:?}", stop.descs);
                assert!(
                    stop.descs[0].contains(" ago · /work/") && stop.descs[0].ends_with(" · hi"),
                    "{:?}",
                    stop.descs
                );
                assert!(sub(&app, 1).iter().find(|s| s.arg == "stop").unwrap().items.is_empty(), "no remote rows");
                assert!(sub(&app, 1).iter().any(|s| s.arg == "new"));

                let asked = app.prompt.agents_asked;
                app.request_agents();
                assert!(!app.prompt.agents_busy && app.prompt.agents_asked == asked, "one ask per ten seconds");
                app.prompt.composer.set_text("/model ");
                app.prompt.agents_asked = None;
                app.request_agents();
                assert!(!app.prompt.agents_busy, "only /agents and /remote ask");
            });
        }
    }

    #[test]
    fn remote_lists_only_remote_agents_and_refuses_a_remote_that_cannot_start_one() {
        mu_testutil::home();
        for deferred in [false, true] {
            let dir = fresh_dir();
            let path = session_file(&dir, "other", &dir, "hi", 0.0);
            serve_runs(vec![live(&path, "agent")]);
            let (mut app, mut rx, _cmds) = app_with(deferred, dir);
            in_local(async {
                app.remote_cmd("");
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("no agents on your remotes")).await;
                let t = transcript_text(&app);
                assert!(t.contains("no remote offers to start an agent") && !t.contains("other"), "{deferred}: {t}");
                app.remote_cmd("new far --model x");
                pump(&mut app, &mut rx, |a| transcript_text(a).contains("no remote `far` can start an agent")).await;
                app.remote_cmd("new");
                app.remote_cmd("nosuch");
                app.remote_cmd("notify other");
                let t = transcript_text(&app);
                assert!(t.contains("usage: /remote new <remote> [args…]"), "{deferred}: {t}");
                assert!(
                    t.contains("usage: /remote [stop|cancel|notify|attach <id> [text] | new <remote> [args…] | update"),
                    "{t}"
                );
                assert!(t.contains("usage: /remote notify <id> <text>"), "{deferred}: {t}");
            });
        }
    }

    #[test]
    fn remote_update_and_status_run_the_commands_the_source_offers() {
        mu_testutil::home();
        let dir = fresh_dir();
        let script = |name: &str, body: String| {
            let p = dir.join(name);
            mu_testutil::write_executable(&p, format!("#!/bin/sh\n{body}\n"));
            p
        };
        let act = script(
            "act.sh",
            "echo \"{\\\"remote\\\":\\\"$1\\\",\\\"status\\\":\\\"updated\\\",\\\"reason\\\":\\\"$*\\\"}\"".into(),
        );
        let cmd = |verb: &str| format!("[\"/bin/sh\",\"{}\",\"far\",\"{verb}\"]", act.display());
        let source = script(
            "src.sh",
            format!(
                "echo '{{\"remote\":\"far\",\"new\":[\"x\"],\"update\":{},\"status\":{}}}'",
                cmd("update"),
                cmd("status")
            ),
        );
        let (mut app, mut rx, _cmds) = app_with(false, dir.clone());
        let local = LocalHost::new(app.services.providers.clone(), app.ctx.clone(), app.plugins.clone(), dir.clone())
            .with_session_sources(vec![vec![source.display().to_string()]]);
        app.host = Rc::new(local);
        in_local(async {
            app.remote_cmd("update far --no-restart");
            pump(&mut app, &mut rx, |a| transcript_text(a).contains("far: updated")).await;
            let t = transcript_text(&app);
            assert!(t.contains("far update --no-restart --json"), "{t}");
            app.remote_cmd("update --all");
            pump(&mut app, &mut rx, |a| transcript_text(a).matches("far: updated").count() == 2).await;
            app.remote_cmd("update nosuch");
            pump(&mut app, &mut rx, |a| transcript_text(a).contains("nosuch offers no `update`")).await;
        });
    }
}
