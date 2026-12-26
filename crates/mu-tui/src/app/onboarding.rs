//! First-task setup: permissions, imports, sign-in and model choice. Everything goes through host
//! calls, so it sets up the machine the agent runs on. A prompt that cannot be sent yet waits here,
//! not in the composer, where typed commands would be appended to it.

use super::*;
use crate::host::mcp::{FoundRow, MCP_ADD, MCP_SERVERS, McpServers, NewEntry};
use crate::host::models as models_host;
use crate::host::permissions::{PERMISSIONS_SET_MODE, SetMode};
use crate::widgets::overlay::SetupPick;
use crate::widgets::select::{Item, Select};
use mu_base::mcp::Level;
use mu_base::models::split_level;
use mu_base::permissions::PermissionMode;
use mu_front::host::models::{ImportArgs, ImportOffersArgs, Imported};
use mu_front::host::onboarding::{Check, Issue, ModelReadiness, READINESS, Readiness, SET_DEFAULT, SetDefault};

pub(super) struct Onboarding {
    /// The first prompt may be sent: nothing below matters any more.
    pub(super) open: bool,
    /// Setup has asked the user something, so a held prompt goes back to the composer instead of
    /// being sent.
    pub(super) active: bool,
    pub(super) checking: bool,
    pub(super) held: Vec<UserInput>,
    /// The next step waits for the dialog or typed input on screen to end.
    waiting: bool,
    seq: u64,
    /// The session's model, without its thinking level, when the last check ran.
    asked: String,
    readiness: Option<Readiness>,
    /// The model, without its thinking level, last found ready to send to.
    verified: Option<String>,
    /// The host predates the readiness calls: only sign-in and model choice are offered.
    legacy: bool,
    signing_in: bool,
    imported: bool,
    mcp_done: bool,
    mcp_added: Vec<String>,
    model_sent: bool,
}

impl Default for Onboarding {
    fn default() -> Self {
        Self {
            open: true,
            active: false,
            checking: false,
            held: Vec::new(),
            waiting: false,
            seq: 0,
            asked: String::new(),
            readiness: None,
            verified: None,
            legacy: false,
            signing_in: false,
            imported: false,
            mcp_done: false,
            mcp_added: Vec::new(),
            model_sent: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Why {
    Startup,
    Send,
    SignedIn,
}

fn base(selector: &str) -> String {
    split_level(selector).0.to_string()
}

fn row(label: impl Into<String>, detail: impl Into<String>, pick: SetupPick) -> (Item, SetupPick) {
    (Item { label: label.into(), detail: detail.into() }, pick)
}

impl App {
    /// Asks the host, once at start-up, whether this profile still has setup to do.
    pub(super) fn onboarding_start(&mut self) {
        self.onboarding.open = false;
        self.onboarding_check(Why::Startup);
    }

    /// Whether a prompt may be sent now.
    pub(super) fn onboarding_clears(&mut self) -> bool {
        let o = &mut self.onboarding;
        if !o.open && (self.agent.running || self.agent.observing) {
            return true;
        }
        let model = &self.agent.status.model_id;
        if !o.open && !o.active && !model.is_empty() && o.verified.as_deref() == Some(base(model).as_str()) {
            o.open = true;
        }
        o.open
    }

    /// Keeps a prompt that cannot be sent yet and finds out what is missing.
    pub(super) fn onboarding_hold(&mut self, input: UserInput) {
        self.onboarding.held.push(input);
        self.screen.dirty = true;
        if !self.onboarding.checking {
            self.onboarding_check(Why::Send);
        }
    }

    /// Whether a command that starts a task may run now; otherwise it waits as typed, like a prompt.
    pub(super) fn onboarding_gate(&mut self, typed: String) -> bool {
        let clear = self.onboarding_clears();
        if !clear {
            self.onboarding_hold(UserInput { text: typed.clone(), command: Some(typed), ..Default::default() });
        }
        clear
    }

    /// The session's model arrived or changed since the last check, as `--model` does after start-up.
    fn onboarding_stale(&self) -> bool {
        !self.agent.status.model_id.is_empty() && base(&self.agent.status.model_id) != self.onboarding.asked
    }

    /// A status arrived: a step asked about another model is asked again.
    pub(super) fn onboarding_status(&mut self) {
        let o = &self.onboarding;
        if !o.open
            && !o.checking
            && o.readiness.as_ref().is_some_and(|r| !r.permission_required)
            && matches!(self.dialogs.shown, Some(Overlay::Onboarding { .. }))
            && self.onboarding_stale()
        {
            self.dialogs.shown = None;
            self.onboarding_check(Why::Send);
        }
    }

    /// Enter on an empty composer while setup is unfinished takes it up again. True when it did.
    pub(super) fn onboarding_resume(&mut self) -> bool {
        let o = &self.onboarding;
        if o.open || !o.active || o.checking || !self.prompt.composer.text().is_empty() {
            return false;
        }
        self.onboarding_check(Why::Send);
        true
    }

    /// Esc while the check of a held prompt runs: the prompt goes back. True when it did.
    pub(super) fn onboarding_cancel_check(&mut self) -> bool {
        if self.onboarding.open || !self.onboarding.checking || self.onboarding.held.is_empty() {
            return false;
        }
        self.onboarding.seq += 1;
        self.onboarding.checking = false;
        self.onboarding_return_held();
        true
    }

    /// A sign-in saved something.
    pub(super) fn onboarding_signed_in(&mut self) {
        if !self.onboarding.open && std::mem::take(&mut self.onboarding.signing_in) {
            self.onboarding_check(Why::SignedIn);
        }
    }

    pub(super) fn onboarding_setting_up(&self) -> bool {
        !self.onboarding.open && self.onboarding.active
    }

    fn onboarding_check(&mut self, why: Why) {
        self.onboarding.seq += 1;
        let seq = self.onboarding.seq;
        self.onboarding.checking = true;
        self.onboarding.asked = base(&self.agent.status.model_id);
        self.screen.dirty = true;
        let selector = Some(self.agent.status.model_id.clone()).filter(|m| !m.is_empty());
        if self.onboarding.legacy {
            let r = self.legacy_readiness();
            return self.onboarding_readiness(why, Ok(r));
        }
        self.host_call(READINESS, &Check { selector }, move |app, r: Result<Readiness, String>| {
            if app.onboarding.seq == seq {
                app.onboarding_readiness(why, r);
            }
        });
    }

    fn legacy_readiness(&self) -> Readiness {
        let model = &self.agent.status.model_id;
        Readiness {
            new_profile: false,
            permission_required: false,
            permissions_flag: None,
            saved_permission: None,
            default_model: None,
            model: match model.is_empty() {
                true => ModelReadiness::NoModel,
                false => ModelReadiness::Ready { selector: model.clone() },
            },
        }
    }

    fn onboarding_readiness(&mut self, why: Why, r: Result<Readiness, String>) {
        self.onboarding.checking = false;
        self.screen.dirty = true;
        let r = match r {
            Ok(r) => r,
            Err(e) if e.contains("has no call") || e.contains("requires wire") => {
                self.onboarding.legacy = true;
                if why == Why::Startup && self.onboarding.held.is_empty() {
                    return;
                }
                self.legacy_readiness()
            }
            Err(e) => {
                if why != Why::Startup || !self.onboarding.held.is_empty() {
                    self.onboarding.active = true;
                    self.error(&format!("cannot check that the model is ready: {e}"));
                }
                return;
            }
        };
        if !self.onboarding.legacy && self.onboarding_stale() {
            return self.onboarding_check(why);
        }
        if let (true, ModelReadiness::Ready { selector }) = (r.can_send(), &r.model) {
            self.onboarding.verified = Some(base(selector));
        }
        let can_send = r.can_send();
        let new_profile = r.new_profile;
        self.onboarding.readiness = Some(r);
        if why == Why::Startup && self.onboarding.held.is_empty() {
            // A returning profile is helped when it sends, with the model the session has by then.
            if can_send || !new_profile {
                return;
            }
            // The setup steps offer the same imports.
            if matches!(self.dialogs.shown, Some(Overlay::ModelImport { .. })) {
                self.dialogs.shown = None;
            }
        }
        if can_send && !self.onboarding.active {
            return self.onboarding_finish();
        }
        if why == Why::SignedIn
            && self.dialogs.shown.is_none()
            && !self.typing()
            && matches!(self.onboarding.readiness.as_ref().map(|r| &r.model), Some(ModelReadiness::NoModel))
        {
            return self.request_models();
        }
        self.onboarding_advance();
    }

    /// Shows the next unfinished step, or finishes.
    fn onboarding_advance(&mut self) {
        if self.onboarding.open || self.onboarding.checking {
            return;
        }
        let Some(r) = self.onboarding.readiness.clone() else { return };
        if self.dialogs.shown.is_some() || self.typing() {
            self.onboarding.waiting = true;
            return;
        }
        self.onboarding.waiting = false;
        self.onboarding.active = true;
        if !r.permission_required && self.onboarding_stale() {
            return self.onboarding_check(Why::Send);
        }
        let setup = r.new_profile && !self.onboarding.legacy;
        if r.permission_required {
            self.ask_setup_permissions();
        } else if setup && !self.onboarding.imported {
            self.ask_setup_import();
        } else if setup && !self.onboarding.mcp_done {
            self.ask_setup_mcp();
        } else if !matches!(r.model, ModelReadiness::Ready { .. }) {
            self.ask_setup_model(&r.model);
        } else {
            self.onboarding_finish();
        }
    }

    /// The step that waited for the screen to be free.
    pub(super) fn onboarding_after_dialog(&mut self) {
        if self.onboarding.waiting && self.dialogs.shown.is_none() {
            self.onboarding_advance();
        }
    }

    fn onboarding_finish(&mut self) {
        self.onboarding.open = true;
        if self.agent.status.model_id.is_empty()
            && !self.onboarding.model_sent
            && let Some(Readiness { default_model, model: ModelReadiness::Ready { selector }, .. }) =
                &self.onboarding.readiness
        {
            let selector = match default_model {
                Some(d) if base(d) == base(selector) => "@default".into(),
                _ => selector.clone(),
            };
            self.send(Command::SetModel(selector));
        }
        if self.onboarding.active {
            let saved = !self.onboarding.held.is_empty();
            self.onboarding_return_held();
            return self.notice(match saved {
                true => "Setup is done. Your question is back below: press Enter to send it.",
                false => "Setup is done. Type your first question.",
            });
        }
        for input in std::mem::take(&mut self.onboarding.held) {
            // A held command runs again; its invocation is not a prompt.
            match input.command.as_deref().filter(|c| *c == input.text) {
                Some(typed) => self.slash(typed.trim_start_matches('/')),
                None => self.send_prompt(input, false),
            }
        }
    }

    fn onboarding_return_held(&mut self) {
        let held = std::mem::take(&mut self.onboarding.held);
        for input in held {
            // A skill or command goes back as typed.
            let input = match input.command.clone() {
                Some(typed) => UserInput::from(typed),
                None => input,
            };
            self.restore_queued(vec![input]);
        }
    }

    /// The host's name in setup titles: empty on this machine.
    fn setup_where(&self) -> &'static str {
        if self.host.is_remote() { " on the remote host" } else { "" }
    }

    fn open_setup(&mut self, title: &str, context: &str, rows: Vec<(Item, SetupPick)>) {
        let (items, picks) = rows.into_iter().unzip();
        let sel = Select::new(title, items).context(context);
        self.open_overlay(Overlay::Onboarding { sel, picks });
    }

    fn ask_setup_permissions(&mut self) {
        let saved = match self.onboarding.readiness.as_ref().and_then(|r| r.permissions_flag) {
            Some(flag) => format!("This run keeps --permissions {}. Choose for future runs.", flag.as_str()),
            None => format!("Saved for this profile{}; /permissions changes it.", self.setup_where()),
        };
        let context = format!("{saved} Project reads and read-only commands can run in all modes.");
        self.open_setup(
            "What may mu do without asking?",
            &context,
            vec![
                row("Ask first", "ask for edits and commands", SetupPick::Mode(PermissionMode::Ask)),
                row("Allow edits", "project edits and web fetches", SetupPick::Mode(PermissionMode::Edits)),
                row("Unrestricted", "any edit or command", SetupPick::Mode(PermissionMode::Yolo)),
            ],
        );
    }

    fn ask_setup_import(&mut self) {
        self.onboarding.checking = true;
        let seq = self.onboarding.seq;
        let args = ImportOffersArgs { include_runtimes: true };
        self.host_call(models_host::IMPORT_OFFERS, &args, move |app, r: Result<Vec<ImportOffer>, String>| {
            if app.onboarding.seq != seq {
                return;
            }
            app.onboarding.checking = false;
            let offers = r.unwrap_or_else(|e| {
                app.error(&format!("cannot look for settings to copy: {e}"));
                Vec::new()
            });
            if offers.is_empty() {
                app.onboarding.imported = true;
                return app.onboarding_advance();
            }
            let context = offers
                .iter()
                .map(|o| {
                    let lines = o.lines.iter().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n");
                    format!("Found in {}:\n{lines}", o.source)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut rows: Vec<_> = offers
                .into_iter()
                .filter_map(|o| {
                    Some(row(
                        format!("Copy from {}", o.source),
                        "only the settings shown",
                        SetupPick::Import { source: o.source, preview: o.preview? },
                    ))
                })
                .collect();
            rows.push(row("Don't copy", "choose a model yourself", SetupPick::SkipImport));
            app.open_setup("Copy model settings from another tool?", &context, rows);
        });
    }

    fn ask_setup_mcp(&mut self) {
        self.onboarding.checking = true;
        let seq = self.onboarding.seq;
        self.host_call(MCP_SERVERS, &true, move |app, r: Result<McpServers, String>| {
            if app.onboarding.seq != seq {
                return;
            }
            app.onboarding.checking = false;
            let (found, preview) = r.map(|s| (s.found, s.preview)).unwrap_or_else(|e| {
                app.error(&format!("cannot look for MCP servers: {e}"));
                Default::default()
            });
            let added = &app.onboarding.mcp_added;
            let mut rows: Vec<_> = found
                .into_iter()
                .enumerate()
                .filter(|(_, f)| !added.contains(&f.name))
                .filter_map(|(i, FoundRow { tool, name, kind, target, secrets })| {
                    let secrets = match secrets {
                        0 => String::new(),
                        n => format!(" · copies {n} credential value(s)"),
                    };
                    Some(row(
                        format!("Add {name}"),
                        format!("from {tool} · {kind} · {target}{secrets}"),
                        SetupPick::Mcp { row: i, name, preview: preview.clone()? },
                    ))
                })
                .collect();
            if rows.is_empty() {
                app.onboarding.mcp_done = true;
                return app.onboarding_advance();
            }
            let done = if app.onboarding.mcp_added.is_empty() { "Don't add any" } else { "Continue" };
            rows.push(row(done, "/mcp can add them later", SetupPick::SkipMcp));
            app.open_setup("Add MCP servers from your other tools?", "MCP servers give mu extra tools.", rows);
        });
    }

    fn ask_setup_model(&mut self, model: &ModelReadiness) {
        let place = self.setup_where();
        let later = row("Not now", "your question stays saved", SetupPick::Later);
        match model {
            ModelReadiness::Blocked { issue, provider, message } => {
                let mut rows = Vec::new();
                use mu_base::models::{ANTIGRAVITY_PROVIDER, CLAUDE_CODE_PROVIDER, CODEX_PROVIDER};
                let cli =
                    matches!(provider.as_deref(), Some(CLAUDE_CODE_PROVIDER | ANTIGRAVITY_PROVIDER | CODEX_PROVIDER));
                if !cli && matches!(issue, Issue::SignIn | Issue::Gateway) {
                    rows.push(row("Sign in", "or check the sign-in", SetupPick::SignIn(provider.clone())));
                }
                rows.push(row("Choose another model", "", SetupPick::ChooseModel));
                rows.push(row("Try again", "after fixing it", SetupPick::Retry));
                rows.push(later);
                self.open_setup(&format!("The model is not ready{place}"), message, rows);
            }
            _ => self.open_setup(
                &format!("Set up a model{place}"),
                "Sign in to a provider, then choose which of its models to use.",
                vec![
                    row("Sign in", "a subscription or an API key", SetupPick::SignIn(None)),
                    row("Choose a model", "already signed in", SetupPick::ChooseModel),
                    later,
                ],
            ),
        }
    }

    pub(super) fn on_setup_pick(&mut self, pick: Option<SetupPick>) {
        let Some(pick) = pick else { return };
        match pick {
            SetupPick::Mode(mode) => {
                self.host_call(PERMISSIONS_SET_MODE, &SetMode { mode }, move |app, r: Result<(), String>| match r {
                    Ok(()) => {
                        if app.onboarding.readiness.as_ref().is_some_and(|r| r.permissions_flag.is_none()) {
                            app.send(Command::SetPermissionMode(mode));
                        }
                        if let Some(r) = &mut app.onboarding.readiness {
                            r.permission_required = false;
                            r.saved_permission = Some(mode);
                        }
                        app.onboarding_advance();
                    }
                    Err(e) => app.error(&format!("could not save the permission choice: {e}")),
                });
            }
            SetupPick::SkipImport => {
                self.onboarding.imported = true;
                self.onboarding_advance();
            }
            SetupPick::Import { source, preview } => {
                self.host_call(
                    models_host::IMPORT_MODELS,
                    &ImportArgs::Previewed { source: source.clone(), preview },
                    move |app, r: Result<Imported, String>| {
                        app.onboarding.imported = r.is_ok();
                        match r {
                            Ok(done) => {
                                app.refresh_commands();
                                app.notice(&format!("copied {source}'s settings to {}", done.path.display()));
                                if !done.failed.is_empty() {
                                    app.error(&format!("not written: {}", done.failed.join("; ")));
                                }
                            }
                            Err(e) => app.error(&e),
                        }
                        app.onboarding_check(Why::Send);
                    },
                );
            }
            SetupPick::SkipMcp => {
                self.onboarding.mcp_done = true;
                self.onboarding_advance();
            }
            SetupPick::Mcp { row, name, preview } => {
                let args = (Level::User, name.clone(), NewEntry::Previewed { preview, row });
                self.host_call(MCP_ADD, &args, move |app, r: Result<PathBuf, String>| {
                    if r.is_ok() {
                        app.onboarding.mcp_added.push(name.clone());
                    }
                    match r {
                        Ok(path) => app.run_effects(mu_front::flow::mcp::apply(
                            format!("added mcp:{name} to {}", path.display()),
                            false,
                        )),
                        Err(e) => app.error(&e),
                    }
                    app.onboarding_advance();
                });
            }
            SetupPick::SignIn(provider) => {
                self.onboarding.signing_in = true;
                self.login(provider.as_deref().filter(|p| super::chatgpt::is_chatgpt(p)).unwrap_or_default());
            }
            SetupPick::ChooseModel => self.request_models(),
            SetupPick::Retry => self.onboarding_check(Why::Send),
            SetupPick::Later => {}
            SetupPick::UseModel { selector, save: false } => self.use_setup_model(selector),
            SetupPick::UseModel { selector, save: true } => {
                let args = SetDefault { selector: selector.clone() };
                self.host_call(SET_DEFAULT, &args, move |app, r: Result<(), String>| match r {
                    Ok(()) => {
                        app.refresh_commands();
                        app.use_setup_model(selector);
                    }
                    Err(e) => {
                        app.error(&format!("could not save the default model: {e}"));
                        app.onboarding_advance();
                    }
                });
            }
        }
    }

    /// A model picked in the picker while setup runs: it is checked before anything uses it.
    pub(super) fn setup_model_chosen(&mut self, selector: String) {
        self.onboarding.signing_in = false;
        if self.onboarding.legacy {
            return self.use_setup_model(selector);
        }
        self.onboarding.seq += 1;
        let seq = self.onboarding.seq;
        self.onboarding.checking = true;
        let args = Check { selector: Some(selector.clone()) };
        self.host_call(READINESS, &args, move |app, r: Result<Readiness, String>| {
            if app.onboarding.seq != seq {
                return;
            }
            app.onboarding.checking = false;
            match r {
                Ok(r) if matches!(r.model, ModelReadiness::Ready { .. }) && !r.permission_required => {
                    if selector.starts_with('@') {
                        return app.use_setup_model(selector);
                    }
                    let current = match &r.default_model {
                        Some(d) => format!("The default is now {d}."),
                        None => "No default is saved yet: without one mu asks again next time.".into(),
                    };
                    app.open_setup(
                        &format!("Use {selector} from now on?"),
                        &current,
                        vec![
                            row(
                                "Save as my default",
                                "for new sessions too",
                                SetupPick::UseModel { selector: selector.clone(), save: true },
                            ),
                            row("This session only", "", SetupPick::UseModel { selector, save: false }),
                        ],
                    );
                }
                Ok(r) => {
                    app.onboarding.readiness = Some(r);
                    app.onboarding_advance();
                }
                Err(e) => app.error(&format!("cannot check that the model is ready: {e}")),
            }
        });
    }

    fn use_setup_model(&mut self, selector: String) {
        self.send(Command::SetModel(selector.clone()));
        self.onboarding.model_sent = true;
        self.onboarding.verified = Some(base(&selector));
        if let Some(r) = &mut self.onboarding.readiness {
            r.model = ModelReadiness::Ready { selector };
        }
        self.onboarding_advance();
    }

    /// The held prompt and what is being waited for, above the composer.
    pub(super) fn onboarding_bar(&self, w: usize) -> Vec<Line> {
        let o = &self.onboarding;
        if o.open {
            return Vec::new();
        }
        let mut out: Vec<Line> = o
            .held
            .iter()
            .map(|i| {
                let text = i.command.as_deref().unwrap_or(&i.text).replace('\n', " ");
                styled(trunc(&format!("↳ saved question: {text}"), w), |_| dim())
            })
            .collect();
        let hint = if o.checking && !o.held.is_empty() {
            Some(format!("checking the model… {} takes the question back", self.keys.label(&keymap::WIZARD_CANCEL)))
        } else if o.active && !o.checking && self.dialogs.shown.is_none() && !self.typing() {
            Some("setup paused: Enter on an empty line resumes".into())
        } else {
            None
        };
        out.extend(hint.map(|h| styled(trunc(&h, w), |_| theme::get().fg(Role::Warn))));
        out
    }
}
