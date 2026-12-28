//! The setup flows in the app: one driver over mu-front's `FlowSlot`, the panel's screens and
//! the keys the panel takes. The driver calls no host and draws nothing. It returns `Act`s, which the shell carries
//! out (a call on the session's bridge, a line in its transcript, the browser, the composer's bullets); host replies
//! and pushed values come back through `reply` and `pushed`. Typed text is kept here, zeroized, and leaves only in
//! the argument of the call that sends it.
use crate::ux::Confirmed;
use crate::ux::buttons::{ButtonFocus, ButtonKey};
use crate::ux::secret::Entry;
use crate::views::setup::login;
use crate::views::setup::{Common, Hit, Panel, Row, Status, Tone, custom, mcp, offers, signin, web};
use mu_base::chatgpt::PROVIDER_ID;
use mu_common::secret::Secret;
use mu_front::flow::custom::panel::{Answer as CustomAnswer, Want};
use mu_front::flow::dependencies as dependency_flow;
use mu_front::flow::key::{KeyOption, Offer as KeyOfferStep};
use mu_front::flow::{Effect, FlowSlot, Screen, Tag, key};
use mu_front::host::chatgpt as chatgpt_host;
use mu_front::host::context::{CONTEXT_TRUST, RefusedImport, Trusted, dirs_of};
use mu_front::host::gateway_login::{GATEWAY_LOGINS, GATEWAY_STEP, GatewayStep, LoginRow};
use mu_front::host::keys::{KEY_ROWS, KEY_TARGET, KeyFacts, KeyInfo, LoginTarget};
use mu_front::host::mcp::MCP_TRUST;
use mu_front::host::models::{ANTIGRAVITY_PROBE, CLAUDE_PROBE, CODEX_PROBE, IMPORT_MODELS, Imported};
use mu_front::host::startup::{self, ImportOffer, Startup, UntrustedFile};
use mu_front::host::web::{WEB_STATE, WebState};
use mu_front::host::{Pushed, decode};
use mu_front::keymap::Keymap;
use mu_front::open::OpenUrl;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::rc::Rc;

mod commands;
mod logout_theme;
mod mcp_panel;
mod memory_panel;
mod models_panel;

/// The step of the driver's own calls (`Tag::unowned(OWN)`), told apart from the flows' by their `note`, which holds
/// the sequence number the call was made under.
const OWN: u32 = 900;
/// Background model-source refreshes while the `/roles` model picker is open; `note` holds `models_refresh`.
const REFRESH_SOURCES_STEP: u32 = 901;
const REFRESH_SOURCE_STEP: u32 = 902;
const REFRESH_ROWS_STEP: u32 = 903;

/// What a command starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// `/login`: the picker of every sign-in and key.
    Login,
    /// `/login chatgpt`: the sign-in at once.
    ChatGpt,
    /// `/web`.
    Web,
    /// `/memory`: the memory files, notes and history.
    Memory,
    /// `/roles`: the roles of the active model set.
    Models,
    /// `/modelset`: the model sets.
    ModelSets,
    /// `/logout`: a key or the sign-in to remove.
    Logout,
    /// `/theme`: the themes, previewed as the highlight moves.
    Theme,
    /// `/mcp`: the servers and their actions.
    Mcp,
    /// `/mcp add`.
    McpAdd,
    /// Settings: what omp or pi has that can be copied, offered again.
    ImportOffer,
    /// Settings: this project's MCP servers that wait for trust, offered again.
    TrustOffer,
    /// `/mcp import`.
    McpImport,
    /// `/dependencies`: optional runtimes, gateways and prediction data.
    Dependencies,
}

/// A startup offer: what another tool has to copy, or the project's MCP servers that wait for trust.
pub enum Offer {
    Import(Vec<ImportOffer>),
    Trust(Vec<UntrustedFile>),
    /// Context-file `@`-imports refused until their directory is trusted.
    ContextTrust(Vec<RefusedImport>),
}

/// What the shell carries out for the driver.
pub enum Act {
    /// A host call on the session's bridge. Its answer comes back through `Setup::reply` with the same tag.
    Call { tag: Tag, name: &'static str, args: Value },
    /// A line for the session's transcript.
    Say(String),
    /// An error line for the session's transcript.
    Fail(String),
    /// Open the link when the window may (`refused` says why it did not).
    Open { url: OpenUrl, refused: String },
    /// The composer shows bullets (`true`) or what it holds (`false`).
    Mask(bool),
    /// The agent's model reloads.
    RefreshModel,
    /// The agent's tools are listed again.
    RefreshTools,
    /// The agent reads its context files again.
    ReloadContext,
    /// A session command, not a host setup call.
    SetContextLimit(bool),
    /// The `/` menu's entries are read again.
    RefreshCommands,
    /// The platform's alert asks `title`; the answer comes back through `Setup::confirmed`.
    Confirm { title: String, detail: String, ok: &'static str },
    /// Open this memory file in the editor beside the session.
    OpenMemory(PathBuf),
    /// The agent's model is set (`/modelset`): a selector.
    SetModel(String),
    /// The window shows this theme (a preview, or the theme kept, or the one Esc restores).
    Theme(&'static str),
    /// The theme is kept: written to `[theme] source`.
    SaveTheme(&'static str),
    /// The web search setup an agent's call waits on ended: whether a backend is ready.
    WebDone(bool),
}

/// What an alert the driver asked is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    RemoveServer(String),
    UntrustMcp,
    DeleteRole(String),
    DeleteSet(String),
    RemoveKey(KeyInfo),
    SignOut,
    RevertMemory(String),
    Dependencies,
}

// Arguments can hold a typed key, so `Debug` names the call and shows none of them.
impl std::fmt::Debug for Act {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Act::Call { name, .. } => write!(f, "Call({name})"),
            Act::Say(t) => write!(f, "Say({t:?})"),
            Act::Fail(t) => write!(f, "Fail({t:?})"),
            Act::Open { .. } => f.write_str("Open"),
            Act::Mask(on) => write!(f, "Mask({on})"),
            Act::RefreshModel => f.write_str("RefreshModel"),
            Act::RefreshTools => f.write_str("RefreshTools"),
            Act::RefreshCommands => f.write_str("RefreshCommands"),
            Act::ReloadContext => f.write_str("ReloadContext"),
            Act::SetContextLimit(max) => write!(f, "SetContextLimit({max})"),
            Act::Confirm { title, .. } => write!(f, "Confirm({title:?})"),
            Act::OpenMemory(p) => write!(f, "OpenMemory({})", p.display()),
            Act::SetModel(m) => write!(f, "SetModel({m})"),
            Act::Theme(name) => write!(f, "Theme({name})"),
            Act::SaveTheme(name) => write!(f, "SaveTheme({name})"),
            Act::WebDone(ready) => write!(f, "WebDone({ready})"),
        }
    }
}

/// The rows of a picker on show, and what choosing one does.
#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Login(Vec<LoginTarget>),
    /// The ChatGPT account's menu, one option per row.
    ChatGpt(Vec<KeyOption>),
    /// A key's menu or question, for the provider `provider`.
    Choice {
        provider: String,
        options: Vec<KeyOption>,
    },
    Web,
    Mcp,
    /// The memory panel's screen on show.
    Memory(memory_panel::Screen),
    /// The models panel's screen on show.
    Models(models_panel::Screen),
    /// The keys and the sign-in `/logout` lists, by id.
    Logout(Vec<String>),
    /// The themes; Esc puts `original` back.
    Themes {
        names: Vec<&'static str>,
        original: &'static str,
    },
    /// The configured MCP servers, then Add and Import.
    McpServers(Vec<mcp_panel::Row>),
    /// One server's actions.
    McpActions {
        name: String,
        acts: Vec<mcp_panel::Action>,
    },
    /// The sources an import offer lists (`omp`, `pi`), then Not now.
    Import(Vec<String>),
    /// The files a trust offer lists, with their digests, then Not now.
    Trust(Vec<(PathBuf, String)>),
    /// The directories a context-import offer lists, then Not now.
    ContextTrust(Vec<PathBuf>),
    /// A custom endpoint's list; Esc is `Back` when the screen has one.
    Custom {
        back: bool,
    },
    /// The endpoint's form: `fields` rows, then Cancel and Save (the flow's rows run fields, Save, Cancel).
    CustomForm {
        fields: usize,
    },
    Dependencies,
}

/// What deletes from the secret field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delete {
    Word,
    Line,
}

/// What a typed line is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    /// A pasted key, masked.
    Key,
    /// A `!command` that prints the key, shown as typed.
    Command,
    /// A line of a wizard.
    Text,
    /// A custom endpoint's text field.
    CustomText,
    /// A custom endpoint's key, masked.
    CustomKey,
    /// A new role's name.
    RoleName,
    /// A custom role's description.
    RoleDescription,
    FailoverThreshold,
    /// A new model set's name.
    SetName,
}

/// The field on show: what the composer is locked to, and its label.
struct Typed {
    input: Input,
    label: String,
    value: Entry,
    note: Option<String>,
}

/// What a call the driver made is for, when the flows did not make it.
#[derive(Clone, Debug, PartialEq)]
enum Pending {
    /// The login picker's rows.
    Login,
    /// The gateway's sign-ins, which the picker's rows wait for (the key facts are in `held`).
    Gateways,
    /// A local runtime's readiness (Claude Code, Antigravity), said once it is known.
    Probe(LoginTarget),
    /// An import of `source`'s setup.
    Import(String),
    /// Trusting the offered project files.
    Trust,
    /// Trusting import directories: the offer's, or `/context trust`'s.
    ContextTrust,
    /// `/context`: the trusted directories.
    ContextList,
    /// `/context untrust DIR`.
    ContextUntrust(PathBuf),
    /// A key's target, for the picker's row, a menu's choice or the `/web` setup.
    Target(Then),
    /// The `/web` setup's state.
    Web,
    /// The host's startup offers, asked for again: the import's or the trust's.
    Offer(Start),
    /// A call of the `/mcp` panel.
    Mcp(mcp_panel::Call),
    /// A call of the memory plugin.
    Memory(memory_panel::Call),
    /// A call of the models panel.
    Models(models_panel::Call),
    /// The keys `/logout` lists.
    Logout,
    /// The removal of a key.
    RemoveKey(logout_theme::Removing),
}

#[derive(Clone, Debug, PartialEq)]
enum Then {
    /// Open the key's flow (or its menu).
    Open,
    /// A named command reports an unknown provider.
    CommandLogin(String),
    /// The choice of a key's menu.
    Choice(KeyOption),
    /// Add the key for web search.
    Web,
    /// Remove the key (`/logout`); the id names the provider when the host knows none.
    Remove(String),
}

pub struct Setup {
    keys: Rc<Keymap>,
    slot: FlowSlot,
    /// The host's name, which the panel's header shows; none for a flow that stores nothing on a host.
    host: Option<String>,
    /// Tells one flow's ids from another's; a driver call is answered only under the number it was made with.
    seq: u64,
    pending: Option<(u64, Pending)>,
    /// The picker on show, and what its choice does.
    screen: Option<Panel>,
    pick: Option<Pick>,
    /// The field on show, when a typed line is wanted.
    typed: Option<Typed>,
    /// The sign-in link the host pushed, shown while the ChatGPT sign-in waits.
    link: Option<String>,
    /// The line the last notice or error said, under the panel's title.
    status: Option<Status>,
    chatgpt_signed_in: bool,
    /// The key facts the login picker is built from, while the gateway's sign-ins are read.
    held: Option<KeyFacts>,
    /// The sign-in's prompt hides what is typed: a new prompt's entry is made hidden.
    // gate: allow(secret-bullets) the flow's request to hide the next entry; it carries no text
    masked: bool,
    /// The directory the session works in (the wizard reads its project files from it).
    cwd: PathBuf,
    /// The window's theme, which `/theme` marks and restores.
    theme_now: &'static str,
    /// The roles of the active model set, while `/roles` is open.
    roles: Option<models_panel::Roles>,
    /// The session's mode, which a model set switch is made for.
    mode: Option<String>,
    /// The alert on show, whose answer `confirmed` takes.
    asking: Option<Ask>,
    /// The label of the row to choose in the first picker (`start_at`).
    aim: Option<String>,
    /// Generation counter for background `/roles` source refreshes; stale replies are dropped.
    models_refresh: u64,
    /// Active button of a non-list button row (`Field`, `Link`, `Diff`).
    button_focus: ButtonFocus,
    dependencies: Option<dependency_flow::Flow>,
    dependency_epoch: u64,
}

impl Setup {
    pub fn new(keys: Rc<Keymap>) -> Self {
        Self {
            keys,
            slot: FlowSlot::Idle,
            host: None,
            seq: 0,
            pending: None,
            screen: None,
            pick: None,
            typed: None,
            link: None,
            status: None,
            chatgpt_signed_in: false,
            held: None,
            masked: false,
            cwd: PathBuf::new(),
            theme_now: "",
            roles: None,
            mode: None,
            asking: None,
            aim: None,
            models_refresh: 0,
            button_focus: ButtonFocus::default(),
            dependencies: None,
            dependency_epoch: 0,
        }
    }

    /// Whether the panel has anything to show: a picker, a field, a wait, or a flow that is running.
    pub fn open(&self) -> bool {
        self.screen.is_some()
            || self.typed.is_some()
            || self.pending.is_some()
            || self.asking.is_some()
            || !matches!(self.slot, FlowSlot::Idle)
            || self.dependencies.is_some()
    }

    /// Starts a command's flow on `host`, in `cwd` (what `/mcp add` reads its directory from).
    pub fn start(&mut self, start: Start, host: Option<String>, cwd: &Path) -> Vec<Act> {
        self.aim = None;
        self.host = host;
        self.status = None;
        self.cwd = cwd.to_path_buf();
        match start {
            Start::Mcp => self.mcp_servers(),
            Start::Memory => self.memory_start(),
            Start::Models => self.models_start(),
            Start::ModelSets => self.sets_start(),
            Start::Logout => self.logout_list(),
            Start::Theme => self.start_theme(),
            Start::Login => self.login_list(),
            Start::Dependencies => self.start_dependencies(dependency_flow::Flow::new(dependency_flow::Entry::Manage)),
            Start::ImportOffer | Start::TrustOffer => {
                let seq = self.next();
                self.pending = Some((seq, Pending::Offer(start)));
                vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), startup::STARTUP, Value::Null)]
            }
            Start::ChatGpt => self.begin_chatgpt(),
            Start::Web => {
                let seq = self.next();
                self.pending = Some((seq, Pending::Web));
                vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), WEB_STATE, Value::Null)]
            }
            Start::McpAdd | Start::McpImport => {
                let id = self.next();
                let fx = self.slot.begin_mcp(id, start == Start::McpImport, cwd);
                self.apply(fx)
            }
        }
    }

    /// Asks the host for the login picker's rows.
    fn login_list(&mut self) -> Vec<Act> {
        let seq = self.next();
        self.pending = Some((seq, Pending::Login));
        vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), KEY_ROWS, Value::Null)]
    }

    /// The host's answer to a call of the driver's or of a flow.
    pub fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Act> {
        let mut acts = if tag.flow == 0
            && tag.step == OWN
            && let Some((epoch, token)) = tag.note.strip_prefix("dependency:").and_then(|n| n.split_once(':'))
            && let (Ok(epoch), Ok(token)) = (epoch.parse::<u64>(), token.parse::<u64>())
            && epoch == self.dependency_epoch
        {
            let wants = self.dependencies.as_mut().map_or_else(Vec::new, |flow| flow.reply(token, r));
            self.dependency_wants(wants)
        } else if tag.flow == 0 && tag.step == OWN {
            self.own_reply(&tag.note, r)
        } else if tag.flow == 0 && matches!(tag.step, REFRESH_SOURCES_STEP | REFRESH_SOURCE_STEP | REFRESH_ROWS_STEP) {
            self.models_refresh_reply(tag.step, &tag.note, r)
        } else {
            let fx = self.slot.reply(tag, r);
            self.apply(fx)
        };
        acts.extend(self.settle());
        acts
    }

    /// Starts a flow on the item a Settings row named: when the flow's first picker shows, the row whose label begins
    /// with `item` is chosen at once, as if it had been clicked there.
    pub fn start_at(&mut self, start: Start, host: Option<String>, cwd: &Path, item: Option<String>) -> Vec<Act> {
        let mut acts = self.start(start, host, cwd);
        self.aim = item;
        acts.extend(self.settle());
        acts
    }

    /// Chooses the aimed-at row once a picker is on show. The aim is spent by the first picker, found or not.
    fn settle(&mut self) -> Vec<Act> {
        let Some(aim) = self.aim.clone() else { return Vec::new() };
        let Some(Panel::List(l)) = &mut self.screen else { return Vec::new() };
        self.aim = None;
        match l.rows.iter().position(|r| r.label.starts_with(&aim)) {
            Some(i) => {
                l.selected = i;
                self.choose(Some(i))
            }
            None => Vec::new(),
        }
    }

    /// A value the host pushed: a sign-in's link, a line it reports, or its end.
    pub fn pushed(&mut self, p: Pushed) -> Vec<Act> {
        if p.name == mu_front::host::dependencies::DEPENDENCY_STEP {
            let step = match serde_json::from_value::<mu_front::host::dependencies::Step>(p.data) {
                Ok(step) => step,
                Err(e) => return self.fail(format!("Unreadable dependency progress from the host: {e}")),
            };
            let wants = self.dependencies.as_mut().map_or_else(Vec::new, |flow| flow.step(step));
            return self.dependency_wants(wants);
        }
        if p.name.starts_with("mcp_login_") {
            return self.mcp_pushed(p);
        }
        let unreadable = |what: &str, e: serde_json::Error| format!("Unreadable {what} from the host: {e}");
        let fx = match p.name.as_str() {
            chatgpt_host::URL => match serde_json::from_value::<chatgpt_host::Url>(p.data) {
                Ok(u) => self.slot.chatgpt_url(u.flow, &u.url, &self.keys),
                Err(e) => return self.fail(unreadable("sign-in link", e)),
            },
            chatgpt_host::NOTICE => match serde_json::from_value::<chatgpt_host::Notice>(p.data) {
                Ok(n) => self.slot.chatgpt_notice(n.flow, &n.text),
                Err(e) => return self.fail(unreadable("sign-in message", e)),
            },
            chatgpt_host::DONE => match serde_json::from_value::<chatgpt_host::Done>(p.data) {
                Ok(d) => self.slot.chatgpt_done(d.flow, d.error.map_or(Ok(()), Err)),
                Err(e) => return self.fail(unreadable("sign-in result", e)),
            },
            GATEWAY_STEP => match serde_json::from_value::<GatewayStep>(p.data) {
                Ok(step) => self.slot.gateway_step(step, &self.keys),
                Err(e) => return self.fail(unreadable("sign-in step", e)),
            },
            _ => return Vec::new(),
        };
        self.apply(fx)
    }

    /// Enter: the typed line goes to the flow that wants it, or the row on show is chosen.
    pub fn choose(&mut self, row: Option<usize>) -> Vec<Act> {
        if self.asking.is_some() {
            return Vec::new();
        }
        if row.is_none()
            && let Some((leading, has_primary, _)) = self.button_row_info()
            && let Some(i) = self.button_focus.active(leading + usize::from(has_primary))
            && i < leading
        {
            self.button_focus.reset();
            return self.press(Hit::Leading(i));
        }
        self.button_focus.reset();
        if self.typed.is_some() || self.slot.chatgpt().is_some() || self.slot.mcp_login().is_some() {
            return self.submit();
        }
        if self.slot.gateway().is_some() {
            return Vec::new();
        }
        let selected = match &self.screen {
            // A filter that holds no row leaves nothing to choose.
            Some(Panel::List(l)) if row.is_none() && !l.shown().contains(&l.selected) => return Vec::new(),
            Some(Panel::List(l)) => l.selected,
            Some(Panel::Form(f)) => f.selected,
            // A diff screen's primary button is its only choice.
            Some(Panel::Diff(_)) => 0,
            _ => return Vec::new(),
        };
        let i = row.unwrap_or(selected);
        let Some(pick) = self.pick.clone() else { return Vec::new() };
        let shown = self.screen.take();
        self.status = None;
        match pick {
            Pick::Memory(screen) => self.memory_choose(screen, i),
            Pick::Models(screen) => self.models_choose(screen, i, shown),
            Pick::Logout(ids) => match ids.get(i).cloned() {
                Some(id) => self.logout_pick(id),
                None => Vec::new(),
            },
            Pick::Themes { names, .. } => match names.get(i).copied() {
                Some(name) => {
                    self.pick = None;
                    vec![Act::Theme(name), Act::SaveTheme(name)]
                }
                None => Vec::new(),
            },
            Pick::McpServers(rows) => match rows.get(i).cloned() {
                Some(row) => self.mcp_choose(row),
                None => Vec::new(),
            },
            Pick::McpActions { name, acts } => match acts.get(i).copied() {
                Some(action) => {
                    // The alert shows over the actions, which stay if it is dismissed.
                    if action == mcp_panel::Action::Remove {
                        self.screen = shown;
                    }
                    self.mcp_act(name, action)
                }
                None => Vec::new(),
            },
            Pick::Dependencies => {
                let wants = self.dependencies.as_mut().map_or_else(Vec::new, |flow| flow.pick(Some(i)));
                self.dependency_wants(wants)
            }
            Pick::Login(targets) => {
                self.held = None;
                match targets.get(i).cloned() {
                    Some(LoginTarget::Setup) => {
                        self.start_dependencies(dependency_flow::Flow::new(dependency_flow::Entry::Setup))
                    }
                    Some(LoginTarget::ChatGpt) if self.chatgpt_signed_in => {
                        let rows = signin::account_rows(true);
                        let (menu, options): (Vec<Row>, Vec<KeyOption>) = rows.into_iter().unzip();
                        self.pick = Some(Pick::ChatGpt(options));
                        self.screen = Some(login::menu("ChatGPT sign-in", menu, self.host.clone()));
                        Vec::new()
                    }
                    Some(LoginTarget::ChatGpt) => self.begin_chatgpt(),
                    Some(LoginTarget::Gateway(provider)) => self.begin_gateway(provider),
                    Some(LoginTarget::ApiKey(id)) => self.target_call(id, Then::Open),
                    Some(LoginTarget::CustomProvider(Some(id))) => {
                        let seq = self.next();
                        let fx = self.slot.start_custom_edit(seq, &id);
                        self.apply(fx)
                    }
                    Some(LoginTarget::CustomProvider(None)) => {
                        let seq = self.next();
                        let fx = self.slot.start_custom(seq);
                        self.apply(fx)
                    }
                    Some(t @ (LoginTarget::ClaudeCode | LoginTarget::Antigravity | LoginTarget::Codex)) => self
                        .start_dependencies(dependency_flow::Flow::for_runtime(match t {
                            LoginTarget::ClaudeCode => "claude",
                            LoginTarget::Codex => "codex",
                            _ => "antigravity",
                        })),
                    None => Vec::new(),
                }
            }
            Pick::ChatGpt(options) => match options.get(i).cloned() {
                Some(KeyOption::SignIn) => self.begin_chatgpt(),
                Some(KeyOption::SignOut) => self.ask_sign_out(),
                Some(KeyOption::Forget) => {
                    let fx = self.slot.chatgpt_forget();
                    self.apply(fx)
                }
                _ => Vec::new(),
            },
            Pick::Choice { provider, options } => {
                let Some(option) = options.get(i).cloned() else { return Vec::new() };
                self.choice(&provider, option)
            }
            Pick::Web => {
                let fx = self.slot.web_pick(Some(i));
                self.apply(fx)
            }
            Pick::Import(sources) => match sources.get(i).cloned() {
                Some(source) => {
                    let seq = self.next();
                    self.pending = Some((seq, Pending::Import(source.clone())));
                    vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), IMPORT_MODELS, Value::String(source))]
                }
                None => Vec::new(),
            },
            Pick::Trust(files) => match i {
                0 => {
                    let seq = self.next();
                    self.pending = Some((seq, Pending::Trust));
                    let files: Vec<(PathBuf, String)> = files;
                    let args = serde_json::to_value(Some(files)).unwrap_or(Value::Null);
                    vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), MCP_TRUST, args)]
                }
                _ => Vec::new(),
            },
            Pick::ContextTrust(dirs) => match i {
                0 => {
                    let seq = self.next();
                    self.pending = Some((seq, Pending::ContextTrust));
                    let args = serde_json::to_value(Some(dirs)).unwrap_or(Value::Null);
                    vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), CONTEXT_TRUST, args)]
                }
                _ => Vec::new(),
            },
            Pick::Mcp => {
                let fx = self.slot.mcp_pick(Some(i));
                self.apply(fx)
            }
            Pick::Custom { .. } => {
                let fx = self.slot.custom_answer(CustomAnswer::Pick(i));
                self.apply(fx)
            }
            Pick::CustomForm { fields } => {
                // The form's stops are the fields, Cancel, Save; the flow's rows are the fields, Save, Cancel.
                let flow_row = match i.checked_sub(fields) {
                    None => i,
                    Some(0) => fields + 1,
                    Some(_) => fields,
                };
                let fx = self.slot.custom_answer(CustomAnswer::Pick(flow_row));
                self.apply(fx)
            }
        }
    }

    /// Esc: a list's filter is cleared, else the typed line is given up, the picker closes, or the wait is cancelled,
    /// as the flow says.
    pub fn cancel(&mut self) -> Vec<Act> {
        if self.asking.is_some() {
            return Vec::new();
        }
        self.button_focus.reset();
        if self.dependencies.is_some() {
            let wants = self.dependencies.as_mut().map_or_else(Vec::new, |flow| flow.pick(None));
            return self.dependency_wants(wants);
        }
        if self.typed.is_none()
            && let Some(Panel::List(l)) = &mut self.screen
            && !l.filter.is_empty()
        {
            l.filter.clear();
            return Vec::new();
        }
        if self.slot.mcp_login().is_some() {
            self.typed = None;
            let fx = self.slot.mcp_login_cancel();
            return self.apply(fx);
        }
        if self.slot.gateway().is_some() {
            self.typed = None;
            let fx = self.slot.gateway_cancel();
            return self.apply(fx);
        }
        if self.slot.chatgpt().is_some() {
            self.typed = None;
            let fx = self.slot.chatgpt_cancel();
            return self.apply(fx);
        }
        if let Some(t) = self.typed.take() {
            return match t.input {
                Input::Key | Input::Command => {
                    let fx = self.slot.key_cancel();
                    self.apply(fx)
                }
                Input::Text => {
                    let fx = self.slot.mcp_cancel();
                    self.apply(fx)
                }
                Input::CustomText => {
                    let fx = self.slot.custom_answer(CustomAnswer::Back);
                    self.apply(fx)
                }
                Input::CustomKey => {
                    let fx = self.slot.custom_key_cancelled();
                    self.apply(fx)
                }
                input @ (Input::RoleName | Input::RoleDescription | Input::FailoverThreshold | Input::SetName) => {
                    self.models_text_cancel(input)
                }
            };
        }
        match self.pick.take() {
            Some(Pick::Memory(screen)) => self.memory_back(screen),
            Some(Pick::Models(screen)) => self.models_back(screen),
            Some(Pick::Themes { original, .. }) => {
                self.screen = None;
                vec![Act::Theme(original)]
            }
            // Back from a server's actions is the list again.
            Some(Pick::McpActions { .. }) => {
                self.screen = None;
                self.mcp_servers()
            }
            Some(Pick::CustomForm { .. }) => {
                let fx = self.slot.custom_answer(CustomAnswer::Back);
                self.screen = None;
                self.apply(fx)
            }
            Some(Pick::Web) => {
                let fx = self.slot.web_pick(None);
                self.screen = None;
                self.apply(fx)
            }
            Some(Pick::Mcp) => {
                let fx = self.slot.mcp_pick(None);
                self.screen = None;
                self.apply(fx)
            }
            Some(Pick::Custom { .. }) => {
                let fx = self.slot.custom_answer(CustomAnswer::Back);
                self.screen = None;
                self.apply(fx)
            }
            Some(Pick::Choice { .. }) => {
                self.screen = None;
                let fx = self.slot.key_cancel();
                self.apply(fx)
            }
            // Back from the ChatGPT menu is the login picker again.
            Some(Pick::ChatGpt(_)) => {
                self.screen = None;
                self.login_list()
            }
            Some(
                Pick::Dependencies
                | Pick::Login(_)
                | Pick::Logout(_)
                | Pick::McpServers(_)
                | Pick::Import(_)
                | Pick::Trust(_)
                | Pick::ContextTrust(_),
            ) => {
                self.screen = None;
                self.pending = None;
                Vec::new()
            }
            None => self.cancel_wait(),
        }
    }

    /// Esc on a wait with no picker (a host call, a key being checked): the call is forgotten, and the flow that
    /// waits on it ends, so the panel closes instead of coming back.
    fn cancel_wait(&mut self) -> Vec<Act> {
        self.screen = None;
        self.pending = None;
        let fx = if self.slot.key().is_some() {
            self.slot.key_cancel()
        } else if self.slot.web().is_some() {
            self.slot.web_pick(None)
        } else if self.slot.mcp().is_some() {
            self.slot.mcp_cancel()
        } else if self.slot.custom().is_some() {
            self.slot.custom_cancel()
        } else {
            return Vec::new();
        };
        self.apply(fx)
    }

    /// Moves the highlight of the picker on show (wrapping), or does nothing when no picker shows.
    pub fn step(&mut self, delta: isize) -> Vec<Act> {
        let (n, selected) = match &mut self.screen {
            Some(Panel::List(l)) => {
                l.step(delta);
                return self.theme_preview();
            }
            Some(Panel::Form(f)) => (f.stops(), &mut f.selected),
            _ => return Vec::new(),
        };
        if n > 0 {
            *selected = (*selected as isize + delta).rem_euclid(n as isize) as usize;
        }
        self.theme_preview()
    }

    /// A typed character, or a Backspace (`None`), in the field on show; with no field, the memory history's keys, or
    /// the list's filter.
    pub fn type_text(&mut self, text: Option<&str>) -> Vec<Act> {
        let Some(t) = self.typed.as_mut() else {
            if self.memory_keys() {
                return text.map_or_else(Vec::new, |c| self.memory_key(c));
            }
            let Some(Panel::List(l)) = &mut self.screen else { return Vec::new() };
            let mut filter = l.filter.clone();
            match text {
                Some(s) => filter.push_str(s),
                None => {
                    filter.pop();
                }
            }
            l.set_filter(filter);
            return self.theme_preview();
        };
        match text {
            Some(s) => t.value.push_str(s),
            None => t.value.pop(),
        }
        Vec::new()
    }

    /// A field takes typed text.
    pub fn has_field(&self) -> bool {
        self.typed.is_some()
    }

    /// The list on show has a filter typed: Space is part of it rather than a choice.
    pub fn filtering(&self) -> bool {
        self.typed.is_none() && matches!(&self.screen, Some(Panel::List(l)) if !l.filter.is_empty())
    }

    /// Deletes a word or the whole line of the secret field on show.
    pub fn delete(&mut self, what: Delete) -> Vec<Act> {
        if let Some(t) = self.typed.as_mut() {
            match what {
                Delete::Line => t.value.clear(),
                Delete::Word => t.value.delete_word(),
            }
        }
        Vec::new()
    }

    /// The field's text changed in the live field (a field that is not a secret): the flow's typed line is this.
    pub fn set_text(&mut self, text: &str) {
        if let Some(t) = self.typed.as_mut() {
            t.value.set(text);
        }
    }

    /// The text field the panel shows for the live editor: its placeholder and what it holds. `None` for a secret,
    /// which the panel keeps itself, zeroized, and for a screen with no field.
    pub fn plain_field(&self) -> Option<(String, String)> {
        match self.panel()? {
            Panel::Field(f) => f.value.plain_text().map(|v| (f.placeholder.clone(), v.to_string())),
            Panel::Link(l) => Some(("Paste the redirect URL".into(), l.paste)),
            _ => None,
        }
    }

    fn button_row_info(&self) -> Option<(usize, bool, bool)> {
        match self.panel()? {
            Panel::Field(f) => Some((f.buttons.leading.len(), f.buttons.primary.is_some(), true)),
            Panel::Link(_) => Some((1, true, true)),
            Panel::Diff(d) => Some((d.buttons.leading.len(), d.buttons.primary.is_some(), false)),
            _ => None,
        }
    }

    /// Tab, Shift+Tab and (outside a text field) the arrows/Space/Return on a panel's button row.
    pub fn button_key(&mut self, key: &mu_front::keys::Key) -> Option<Vec<Act>> {
        if self.asking.is_some() {
            return None;
        }
        if matches!(self.screen, Some(Panel::Form(_))) {
            if crate::keys::is(key, crate::keys::Prim::Tab) {
                return Some(self.step(1));
            }
            if crate::keys::is_back_tab(key) {
                return Some(self.step(-1));
            }
            return None;
        }
        let (leading, has_primary, typing) = self.button_row_info()?;
        let count = leading + usize::from(has_primary);
        match self.button_focus.key(key, count, typing)? {
            ButtonKey::Moved => Some(Vec::new()),
            ButtonKey::Activate(i) => {
                self.button_focus.reset();
                let hit = if i < leading { Hit::Leading(i) } else { Hit::Primary };
                Some(self.press(hit))
            }
            ButtonKey::Cancel => Some(self.cancel()),
        }
    }

    /// A click on the panel: a row is chosen; a button does what its key does (Return for the primary one, Esc for
    /// Cancel, and `r` for a memory diff's Revert). A form's buttons are stops after its rows.
    pub fn press(&mut self, hit: Hit) -> Vec<Act> {
        self.button_focus.reset();
        let form = match &self.screen {
            Some(Panel::Form(f)) => {
                let leading = f.buttons.leading.len();
                Some((f.stops() - leading - f.buttons.primary.iter().count(), leading))
            }
            _ => None,
        };
        match (form, hit) {
            (Some((rows, leading)), hit) => match hit {
                Hit::Row(i) => self.choose(Some(i)),
                Hit::Leading(i) => self.choose(Some(rows + i)),
                Hit::Primary => self.choose(Some(rows + leading)),
            },
            (None, Hit::Leading(_)) if matches!(self.screen, Some(Panel::Diff(_))) => self.memory_key("r"),
            (_, Hit::Row(i)) => self.choose(Some(i)),
            (_, Hit::Primary) => self.choose(None),
            (_, Hit::Leading(_)) => self.cancel(),
        }
    }

    /// What the panel shows now, or nothing when it is closed.
    pub fn panel(&self) -> Option<Panel> {
        if let Some(p) = &self.screen {
            return Some(self.decorate(p.clone()));
        }
        if self.slot.chatgpt().is_some() {
            let title = self.flow_title();
            // gate: allow(swallowed-error) the link arrives after the panel opens: it shows blank until then
            let url = self.link.clone().unwrap_or_default();
            let paste = self.typed.as_ref().map_or_else(String::new, |t| t.value.shown());
            let p = signin::link(&title, &url, &paste, None);
            return Some(self.decorate(p));
        }
        if self.slot.gateway().is_some() {
            return Some(self.decorate(self.gateway_panel()));
        }
        if let Some(f) = self.slot.mcp_login() {
            // gate: allow(swallowed-error) the link arrives after the panel opens: it shows blank until then
            let url = self.link.clone().unwrap_or_default();
            let paste = self.typed.as_ref().map_or_else(String::new, |t| t.value.shown());
            return Some(self.decorate(mcp::login(&f.name, &url, &paste, None)));
        }
        if let Some(t) = &self.typed {
            return Some(self.decorate(self.typed_panel(t)));
        }
        if self.dependencies.is_some() {
            return self.screen.clone().or_else(|| {
                Some(self.decorate(Panel::Loading(Common { title: "Dependencies".into(), ..Common::default() })))
            });
        }
        self.open().then(|| self.decorate(Panel::Loading(Common { title: self.flow_title(), ..Common::default() })))
    }

    // ------------------------------------------------------------------------------------------ what the flows say

    /// Carries out what a flow asked: its calls and screens, its notices, the browser, the composer's bullets.
    fn apply(&mut self, fx: Vec<Effect>) -> Vec<Act> {
        let mut acts = Vec::new();
        for e in fx {
            match e {
                Effect::HostCall { tag, name, args } => acts.push(Act::Call { tag, name, args: args.0 }),
                Effect::Notice(text) => {
                    self.status = Some(Status { tone: Tone::Info, line: (&text).into() });
                    acts.push(Act::Say(text));
                }
                Effect::Error(text) => {
                    self.status = Some(Status { tone: Tone::Err, line: (&text).into() });
                    acts.push(Act::Fail(text));
                }
                Effect::Screen(Screen::Close) => {
                    self.screen = None;
                    self.pick = None;
                }
                Effect::Screen(Screen::WebPick { title, context, items }) => {
                    let rows = items.iter().map(|i| login::row(&i.label, &i.detail, false)).collect();
                    let mut p = web::picker(rows, 0, None, None);
                    if let Panel::List(l) = &mut p {
                        l.common.title = title;
                        l.common.notes = vec![context];
                    }
                    self.show(p, Pick::Web);
                }
                Effect::Screen(Screen::McpPick { title, items }) => {
                    let rows = items.iter().map(|i| login::row(&i.label, &i.detail, false)).collect();
                    self.show(mcp::pick(&title, rows, None), Pick::Mcp);
                }
                Effect::Screen(Screen::KeyChoice { title, provider, rows }) => {
                    let (menu, options): (Vec<Row>, Vec<KeyOption>) =
                        rows.into_iter().map(|r| (login::row(&r.label, &r.detail, false), r.option)).unzip();
                    let pick = Pick::Choice { provider, options };
                    self.show(login::menu(&title, menu, None), pick);
                }
                Effect::Screen(Screen::Custom(view)) => {
                    let rows: Vec<Row> = view.rows.iter().map(|i| login::row(&i.label, &i.detail, false)).collect();
                    match view.want {
                        Want::Pick if view.form => {
                            let fields = view.rows.len().saturating_sub(2);
                            let shown = view.rows[..fields].iter().map(|i| (i.label.clone(), i.detail.clone()));
                            let p = custom::form(
                                &view.title,
                                &view.context,
                                shown.collect(),
                                view.preselect.unwrap_or(0),
                                None,
                            );
                            self.show(p, Pick::CustomForm { fields });
                        }
                        Want::Pick => {
                            let p = custom::list(&view.title, &view.context, rows, 0, view.back, None);
                            self.show(p, Pick::Custom { back: view.back });
                        }
                        Want::Text { label, text } => {
                            self.typed = Some(Typed {
                                input: Input::CustomText,
                                label,
                                value: Entry::plain(&text),
                                note: Some(view.title),
                            });
                        }
                        Want::Key => {
                            self.typed = Some(Typed {
                                input: Input::CustomKey,
                                label: "Key".into(),
                                value: Entry::blank(true),
                                note: Some(view.title),
                            });
                        }
                    }
                }
                // The composer is locked to the typed line; the panel's own field takes the text.
                Effect::Lock => {
                    self.typed.get_or_insert_with(|| Typed {
                        input: Input::Command,
                        label: "Command".into(),
                        value: Entry::blank(false),
                        note: None,
                    });
                }
                Effect::Private | Effect::RestoreDraft(_) => {}
                Effect::Mask => {
                    self.masked = true;
                    self.typed =
                        Some(Typed { input: Input::Key, label: "Key".into(), value: Entry::blank(true), note: None });
                    acts.push(Act::Mask(true));
                }
                Effect::Prompt(prompt) => {
                    self.typed =
                        Some(Typed { input: Input::Text, label: prompt, value: Entry::blank(self.masked), note: None });
                }
                Effect::OpenUrl { url, refused } => {
                    self.link = Some(url.url.clone());
                    acts.push(Act::Open { url, refused });
                }
                Effect::RefreshModel => acts.push(Act::RefreshModel),
                Effect::RefreshTools => acts.push(Act::RefreshTools),
                Effect::RefreshCommands => acts.push(Act::RefreshCommands),
                Effect::SignIn => {
                    let fx = self.begin_chatgpt();
                    acts.extend(fx);
                }
                Effect::Unlock => {
                    self.typed = None;
                    self.masked = false;
                    acts.push(Act::Mask(false));
                }
                Effect::Unmask => {
                    self.masked = false;
                    if let Some(t) = self.typed.as_mut() {
                        t.value = Entry::blank(false);
                    }
                    acts.push(Act::Mask(false));
                }
                Effect::TakeDraft => {
                    let fx = self.slot.custom_draft(String::new());
                    acts.extend(self.apply(fx));
                }
                Effect::AskKey => {
                    self.typed = Some(Typed {
                        input: Input::CustomKey,
                        label: "Key".into(),
                        value: Entry::blank(true),
                        note: None,
                    });
                }
                Effect::AddKey(id) => acts.extend(self.target_call(id, Then::Web)),
                Effect::WebSetupDone(ready) => acts.push(Act::WebDone(ready)),
            }
        }
        if !self.open() {
            self.pick = None;
        }
        acts
    }

    /// Shows a picker, replacing the typed line and the wait: the screen a flow asked for is the one on show.
    fn show(&mut self, panel: Panel, pick: Pick) {
        self.typed = None;
        self.screen = Some(panel);
        self.pick = Some(pick);
    }

    /// The driver's own calls' answers.
    fn own_reply(&mut self, note: &str, r: Result<Value, String>) -> Vec<Act> {
        let Some((seq, pending)) = self.pending.take() else { return Vec::new() };
        if note != seq.to_string() {
            self.pending = Some((seq, pending));
            return Vec::new();
        }
        match pending {
            Pending::Login => match decode::<KeyFacts>(r) {
                Ok(facts) => {
                    self.chatgpt_signed_in = facts.chatgpt.as_ref().is_some_and(|c| c.signed_in);
                    let rows = login::rows(&facts, Vec::new());
                    let targets = rows.iter().map(|(_, t)| t.clone()).collect();
                    let panel = login::picker(rows, 0, facts.error.as_deref(), self.host.clone());
                    self.show(panel, Pick::Login(targets));
                    self.held = Some(facts);
                    let seq = self.next();
                    self.pending = Some((seq, Pending::Gateways));
                    vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), GATEWAY_LOGINS, Value::Null)]
                }
                Err(e) => self.fail(format!("Could not read the keys: {e}")),
            },
            Pending::Gateways => {
                let Some(facts) = self.held.take() else { return Vec::new() };
                let error = facts.error.clone();
                // The keys still list when the gateway's sign-ins cannot be read; the picker says so.
                let (gateway, error) = match decode::<Vec<LoginRow>>(r) {
                    Ok(g) => (g, error),
                    Err(e) => {
                        let why = format!("The gateway's sign-ins could not be read: {e}");
                        (Vec::new(), Some(error.map_or(why.clone(), |first| format!("{first}\n{why}"))))
                    }
                };
                let selected = match (&self.screen, &self.pick) {
                    (Some(Panel::List(list)), Some(Pick::Login(targets))) => targets
                        .get(list.selected)
                        .and_then(|_| list.rows.get(list.selected).map(|row| row.label.clone())),
                    _ => None,
                };
                let rows = login::rows(&facts, gateway);
                let selected_index = selected
                    .as_ref()
                    .and_then(|label| rows.iter().position(|(row, _)| &row.label == label))
                    .unwrap_or(0);
                let targets = rows.iter().map(|(_, t)| t.clone()).collect();
                let p = login::picker(rows, selected_index, error.as_deref(), self.host.clone());
                self.show(p, Pick::Login(targets));
                Vec::new()
            }
            Pending::Offer(which) => match decode::<Startup>(r) {
                Ok(start) if which == Start::ImportOffer => {
                    let list: Vec<ImportOffer> = start.import_offer.into_iter().chain(start.pi_import_offer).collect();
                    if list.is_empty() {
                        return self.fail("There is nothing to import: no omp or pi setup is found.".into());
                    }
                    // gate: allow(swallowed-error) no host name is the local host
                    let host = self.host.clone().unwrap_or_default();
                    self.show_offer(host, Offer::Import(list));
                    Vec::new()
                }
                Ok(start) => {
                    if start.untrusted_mcp.is_empty() {
                        return self.fail("Every MCP file of this project is trusted.".into());
                    }
                    // gate: allow(swallowed-error) no host name is the local host
                    let host = self.host.clone().unwrap_or_default();
                    self.show_offer(host, Offer::Trust(start.untrusted_mcp));
                    Vec::new()
                }
                Err(e) => self.fail(format!("Could not read the host's offers: {e}")),
            },
            Pending::Import(source) => match decode::<Imported>(r) {
                Ok(done) => {
                    let mut acts = vec![
                        Act::Say(format!(
                            "imported {source}'s setup ({}):\n{}",
                            done.path.display(),
                            done.lines.join("\n")
                        )),
                        Act::RefreshCommands,
                    ];
                    if !done.failed.is_empty() {
                        acts.push(Act::Fail(format!("not written: {}", done.failed.join("; "))));
                    }
                    acts
                }
                Err(e) => self.fail(e),
            },
            Pending::ContextTrust => match decode::<Trusted>(r) {
                Ok(t) => {
                    let dirs: Vec<String> = t.dirs.iter().map(|d| d.display().to_string()).collect();
                    let mut acts = vec![
                        Act::Say(format!("context files may @-import from {}", dirs.join(", "))),
                        Act::ReloadContext,
                        Act::RefreshCommands,
                    ];
                    let still: Vec<String> = dirs_of(&t.refused).iter().map(|d| d.display().to_string()).collect();
                    if !still.is_empty() {
                        acts.push(Act::Say(format!(
                            "imports from outside the project and mu's directories are still skipped: {}\n/context trust allows them",
                            still.join(", ")
                        )));
                    }
                    acts
                }
                Err(e) => self.fail(e),
            },
            Pending::ContextList => match decode::<Vec<PathBuf>>(r) {
                Ok(dirs) if dirs.is_empty() => {
                    vec![Act::Say("no directories are trusted for @-imports; /context trust DIR adds one".into())]
                }
                Ok(dirs) => {
                    let rows: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
                    vec![Act::Say(format!("context files may @-import from:\n{}", rows.join("\n")))]
                }
                Err(e) => self.fail(e),
            },
            Pending::ContextUntrust(dir) => match decode::<bool>(r) {
                Ok(true) => {
                    vec![
                        Act::Say(format!("no longer trusting {}", dir.display())),
                        Act::ReloadContext,
                        Act::RefreshCommands,
                    ]
                }
                Ok(false) => self.fail(format!("{} is not a trusted directory; see /context list", dir.display())),
                Err(e) => self.fail(e),
            },
            Pending::Trust => match decode::<usize>(r) {
                Ok(0) => vec![Act::Say("no project MCP servers are waiting for trust".into())],
                Ok(_) => self.mcp_apply("trusted the project's MCP servers".into(), true),
                Err(e) => self.fail(e),
            },
            Pending::Probe(target) => {
                let report = match target {
                    LoginTarget::ClaudeCode => decode::<mu_claude::Readiness>(r).and_then(|r| r.report()),
                    LoginTarget::Codex => decode::<mu_codex::Readiness>(r).and_then(|r| r.report()),
                    _ => decode::<mu_antigravity::Readiness>(r).and_then(|r| r.report()),
                };
                match report {
                    Ok(text) => vec![Act::Say(text), Act::RefreshCommands],
                    Err(e) => self.fail(e),
                }
            }
            Pending::Target(then) => match decode::<Option<KeyInfo>>(r) {
                Ok(Some(target)) => match then {
                    Then::Open | Then::CommandLogin(_) => self.open_key(target),
                    Then::Choice(option) => self.key_chosen(target, option),
                    Then::Web => {
                        let id = self.next();
                        let fx = self.slot.begin_key(id, target, Some(false), true);
                        self.apply(fx)
                    }
                    Then::Remove(_) => self.ask_remove_key(target),
                },
                Ok(None) if matches!(then, Then::Remove(_)) => {
                    let Then::Remove(provider) = then else { return Vec::new() };
                    self.fail(format!("No API key support for `{provider}`"))
                }
                Ok(None) if matches!(then, Then::CommandLogin(_)) => {
                    let Then::CommandLogin(provider) = then else { return Vec::new() };
                    self.fail(format!("No API key support for `{provider}`"))
                }
                Ok(None) if then == Then::Web => {
                    let fx = self.slot.web_key_done(false);
                    self.apply(fx)
                }
                Ok(None) => Vec::new(),
                Err(e) => self.fail(e),
            },
            Pending::Mcp(call) => self.mcp_reply(call, r),
            Pending::Memory(call) => self.memory_reply(call, r),
            Pending::Models(call) => self.models_reply(call, r),
            Pending::Logout => self.logout_listed(r),
            Pending::RemoveKey(k) => self.key_removed(k, r),
            Pending::Web => match decode::<WebState>(r) {
                Ok(state) => {
                    let id = self.next();
                    let mut fx = self.slot.begin_web(id, state);
                    fx.extend(self.slot.web_show());
                    self.apply(fx)
                }
                Err(e) => self.fail(format!("Could not read the web search choice: {e}")),
            },
        }
    }

    fn fail(&mut self, text: String) -> Vec<Act> {
        self.status = Some(Status { tone: Tone::Err, line: (&text).into() });
        vec![Act::Fail(text)]
    }

    /// Shows a startup offer on `host`, when no panel is open. Its choices act on the session the shell made current.
    pub fn show_offer(&mut self, host: String, offer: Offer) {
        self.host = Some(host);
        self.status = None;
        match offer {
            Offer::Import(list) => {
                let blocks = list
                    .iter()
                    .map(|o| {
                        let mut b = vec![format!("Found in {}:", o.source)];
                        b.extend(o.lines.iter().cloned());
                        b
                    })
                    .collect();
                let mut rows: Vec<Row> = list
                    .iter()
                    .map(|o| login::row(&format!("Import from {}", o.source), "copy it into models.toml", false))
                    .collect();
                rows.push(login::row("Not now", "ask again next start; /modelset import copies it later", false));
                let sources = list.iter().map(|o| o.source.clone()).collect();
                let panel = offers::import(blocks, rows, self.host.clone());
                self.show(panel, Pick::Import(sources));
            }
            Offer::ContextTrust(refused) => {
                let blocks = refused
                    .iter()
                    .map(|r| vec![r.importer.display().to_string(), format!("  @{}", r.path.display())])
                    .collect();
                let dirs = dirs_of(&refused);
                let shown: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
                let rows = vec![
                    login::row("Trust", &shown.join(", "), false),
                    login::row("Not now", "the imports stay skipped; /context trust allows them later", false),
                ];
                let panel = offers::context_trust(blocks, rows, self.host.clone());
                self.show(panel, Pick::ContextTrust(dirs));
            }
            Offer::Trust(files) => {
                let blocks = files
                    .iter()
                    .map(|f| {
                        let mut b = vec![f.file.display().to_string()];
                        b.extend(f.servers.iter().map(|s| format!("  {}: {}", s.name, s.written)));
                        b
                    })
                    .collect();
                let rows = vec![
                    login::row("Trust", "start them; asked again if the file's servers change", false),
                    login::row("Not now", "they stay off; /mcp trust starts them later", false),
                ];
                let pick = Pick::Trust(files.iter().map(|f| (f.file.clone(), f.digest.clone())).collect());
                let panel = offers::trust(blocks, rows, self.host.clone());
                self.show(panel, pick);
            }
        }
    }

    /// The key's flow for `target`, or its menu when a key is stored and asks about chat.
    fn open_key(&mut self, target: KeyInfo) -> Vec<Act> {
        match key::offer(&target) {
            KeyOfferStep::Show(fx) => self.apply(fx),
            KeyOfferStep::Start => {
                let id = self.next();
                let fx = self.slot.begin_key(id, target, None, false);
                self.apply(fx)
            }
        }
    }

    /// A key's menu or question answered: the flow takes it when one runs; else the key is looked up first.
    fn choice(&mut self, provider: &str, option: KeyOption) -> Vec<Act> {
        if provider == PROVIDER_ID {
            return match option {
                KeyOption::SignIn => self.begin_chatgpt(),
                KeyOption::SignOut => self.ask_sign_out(),
                KeyOption::Forget => {
                    let fx = self.slot.chatgpt_forget();
                    self.apply(fx)
                }
                _ => Vec::new(),
            };
        }
        if let Some(target) = self.slot.key().map(|f| f.target().clone()) {
            let fx = self.slot.key_choice(target, option, &self.keys);
            return self.apply(fx);
        }
        self.target_call(provider.to_string(), Then::Choice(option))
    }

    fn key_chosen(&mut self, target: KeyInfo, option: KeyOption) -> Vec<Act> {
        match option {
            KeyOption::Replace => {
                let id = self.next();
                let fx = self.slot.begin_key(id, target, None, false);
                self.apply(fx)
            }
            KeyOption::SignIn => self.begin_chatgpt(),
            KeyOption::SignOut => self.ask_sign_out(),
            KeyOption::Forget => {
                let fx = self.slot.chatgpt_forget();
                self.apply(fx)
            }
            option => {
                let fx = self.slot.key_choice(target, option, &self.keys);
                self.apply(fx)
            }
        }
    }

    /// Enter in the field on show, or the sign-in's paste field: the text goes to the flow, and the field is emptied.
    fn submit(&mut self) -> Vec<Act> {
        if self.slot.gateway().is_some() {
            let Some(t) = self.typed.take() else { return Vec::new() };
            let fx = self.slot.gateway_text(t.value.expose_for_send().trim());
            return self.apply(fx);
        }
        if self.slot.mcp_login().is_some() {
            let text = self.typed.take().map_or_else(String::new, |t| t.value.expose_for_send().trim().to_string());
            // The sign-in keeps the panel: the field is ready for another paste until it ends.
            self.typed =
                Some(Typed { input: Input::Text, label: String::new(), value: Entry::blank(false), note: None });
            if text.is_empty() {
                return Vec::new();
            }
            let fx = self.slot.mcp_login_paste(text);
            return self.apply(fx);
        }
        if self.slot.chatgpt().is_some() {
            let text = self.typed.take().map_or_else(String::new, |t| t.value.expose_for_send().trim().to_string());
            if text.is_empty() {
                self.typed =
                    Some(Typed { input: Input::Text, label: String::new(), value: Entry::blank(false), note: None });
                return Vec::new();
            }
            let fx = self.slot.chatgpt_paste(text);
            return self.apply(fx);
        }
        let Some(t) = self.typed.take() else { return Vec::new() };
        match t.input {
            Input::Key | Input::Command => {
                let fx = self.slot.key_text(t.value.expose_for_send());
                self.apply(fx)
            }
            Input::Text => {
                let fx = self.slot.mcp_line(t.value.expose_for_send());
                self.apply(fx)
            }
            Input::CustomText => {
                let fx = self.slot.custom_answer(CustomAnswer::Text(t.value.expose_for_send().to_string()));
                self.apply(fx)
            }
            Input::CustomKey => {
                let key = Secret::new(t.value.expose_for_send().to_string());
                let fx = self.slot.custom_key(&key);
                self.apply(fx)
            }
            Input::RoleName | Input::RoleDescription | Input::FailoverThreshold | Input::SetName => {
                self.models_text(t.input, t.value.expose_for_send())
            }
        }
    }

    /// `/login chatgpt` or the row: the sign-in's flow, unless one is waiting already.
    fn begin_chatgpt(&mut self) -> Vec<Act> {
        if self.slot.chatgpt().is_some() {
            return vec![Act::Say("a ChatGPT sign-in is already waiting: paste its redirect URL, or press Esc".into())];
        }
        let id = self.next();
        let fx = self.slot.begin_chatgpt(id);
        self.apply(fx)
    }

    /// A gateway plugin's sign-in for `provider` (`None`: its program asks which), unless one is waiting already.
    fn begin_gateway(&mut self, provider: Option<String>) -> Vec<Act> {
        if self.slot.gateway().is_some() {
            return vec![Act::Say("a sign-in is already waiting: answer it, or press Esc".into())];
        }
        let id = self.next();
        self.link = None;
        let fx = self.slot.begin_gateway(id, provider);
        self.apply(fx)
    }

    /// The gateway sign-in's screen: its link while it waits, its prompt as a field (masked for a secret).
    fn gateway_panel(&self) -> Panel {
        let title = self.flow_title();
        let notes: Vec<String> = self.link.iter().map(|u| format!("If no browser opened, open: {u}")).collect();
        let Some(t) = &self.typed else {
            return Panel::Loading(Common { title, notes, ..Common::default() });
        };
        let mut p = custom::text(&title, &t.label, &t.value, None);
        if let Panel::Field(f) = &mut p {
            f.common.notes = notes;
            f.buttons.primary = Some("Continue");
        }
        p
    }

    /// Asks the host for the key `provider`, and then `then` runs with it.
    fn target_call(&mut self, provider: String, then: Then) -> Vec<Act> {
        let seq = self.next();
        self.pending = Some((seq, Pending::Target(then)));
        vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), KEY_TARGET, Value::String(provider))]
    }

    fn call(&self, tag: Tag, name: &'static str, args: Value) -> Act {
        Act::Call { tag, name, args }
    }

    /// A call of the driver's own whose answer `own_reply` hands to `pending`.
    fn ask(&mut self, pending: Pending, name: &'static str, args: Value) -> Vec<Act> {
        let seq = self.next();
        self.pending = Some((seq, pending));
        vec![self.call(Tag::unowned(OWN).noted(&seq.to_string()), name, args)]
    }

    /// The platform alert's answer. A dismissed alert leaves the panel where it was.
    pub fn confirmed(&mut self, yes: Option<Confirmed>) -> Vec<Act> {
        let Some(ask) = self.asking.take() else { return Vec::new() };
        let Some(yes) = yes else {
            if ask == Ask::Dependencies {
                let wants = self.dependencies.as_mut().map_or_else(Vec::new, |flow| flow.confirmed(false));
                return self.dependency_wants(wants);
            }
            return Vec::new();
        };
        match ask {
            Ask::RemoveServer(name) => {
                self.screen = None;
                self.pick = None;
                self.mcp_remove(name, yes)
            }
            Ask::UntrustMcp => self.mcp_untrust(yes),
            Ask::DeleteRole(name) => self.role_delete(name, yes),
            Ask::DeleteSet(name) => self.set_delete(name, yes),
            Ask::RemoveKey(target) => self.remove_key(target, yes),
            Ask::SignOut => self.sign_out(yes),
            Ask::RevertMemory(sha) => self.memory_revert(sha, yes),
            Ask::Dependencies => {
                let wants = self.dependencies.as_mut().map_or_else(Vec::new, |flow| flow.confirmed(true));
                self.dependency_wants(wants)
            }
        }
    }

    /// The native alert asks first: `ask` is what runs when the user confirms.
    fn ask_alert(&mut self, ask: Ask, title: String, detail: String, ok: &'static str) -> Vec<Act> {
        self.asking = Some(ask);
        vec![Act::Confirm { title, detail, ok }]
    }

    pub(super) fn ask_sign_out(&mut self) -> Vec<Act> {
        self.ask_alert(
            Ask::SignOut,
            "Sign out of ChatGPT?".into(),
            "The tokens are dropped and revoked. You sign in again to use it.".into(),
            "Sign Out",
        )
    }

    fn start_dependencies(&mut self, flow: dependency_flow::Flow) -> Vec<Act> {
        self.dependency_epoch = self.next();
        self.dependencies = Some(flow);
        let wants = self.dependencies.as_mut().expect("dependency flow set").start();
        self.dependency_wants(wants)
    }

    fn dependency_wants(&mut self, wants: Vec<dependency_flow::Want>) -> Vec<Act> {
        let mut acts = Vec::new();
        for want in wants {
            match want {
                dependency_flow::Want::Call { token, name, args } => {
                    acts.push(self.call(
                        Tag::unowned(OWN).noted(&format!("dependency:{}:{token}", self.dependency_epoch)),
                        name,
                        args,
                    ));
                }
                dependency_flow::Want::Pick { title, context, rows } => {
                    let rows = rows.into_iter().map(|r| login::row(&r.label, &r.detail, false)).collect();
                    let mut panel = login::menu(&title, rows, self.host.clone());
                    if let Panel::List(list) = &mut panel {
                        list.common.notes.push(context);
                    }
                    self.show(panel, Pick::Dependencies);
                }
                dependency_flow::Want::Confirm { title, detail, ok } => {
                    self.asking = Some(Ask::Dependencies);
                    acts.push(Act::Confirm { title, detail, ok });
                }
                dependency_flow::Want::Say(text) => acts.push(Act::Say(text)),
                dependency_flow::Want::Fail(text) => acts.push(Act::Fail(text)),
                dependency_flow::Want::Login(target) => {
                    self.dependencies = None;
                    acts.extend(self.dependency_login(target));
                }
                dependency_flow::Want::Refresh => {
                    acts.push(Act::RefreshModel);
                    acts.push(Act::RefreshCommands);
                }
                dependency_flow::Want::Closed => {
                    self.dependencies = None;
                    self.screen = None;
                    self.pick = None;
                }
            }
        }
        acts
    }

    fn dependency_login(&mut self, target: LoginTarget) -> Vec<Act> {
        match target {
            LoginTarget::Gateway(provider) => self.begin_gateway(provider),
            LoginTarget::ApiKey(id) => self.target_call(id, Then::Open),
            LoginTarget::CustomProvider(Some(id)) => {
                let seq = self.next();
                let fx = self.slot.start_custom_edit(seq, &id);
                self.apply(fx)
            }
            LoginTarget::CustomProvider(None) => {
                let seq = self.next();
                let fx = self.slot.start_custom(seq);
                self.apply(fx)
            }
            LoginTarget::ChatGpt => self.begin_chatgpt(),
            LoginTarget::Setup => self.start_dependencies(dependency_flow::Flow::new(dependency_flow::Entry::Setup)),
            t @ (LoginTarget::ClaudeCode | LoginTarget::Antigravity | LoginTarget::Codex) => {
                let (name, what) = match t {
                    LoginTarget::ClaudeCode => (CLAUDE_PROBE, "Claude Code CLI"),
                    LoginTarget::Codex => (CODEX_PROBE, "Codex app-server"),
                    _ => (ANTIGRAVITY_PROBE, "Antigravity ACP"),
                };
                let mut acts = vec![Act::Say(format!("Checking {what} readiness…"))];
                acts.extend(self.ask(Pending::Probe(t), name, Value::Null));
                acts
            }
        }
    }

    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// The title a flow's field, link or wait shows.
    fn flow_title(&self) -> String {
        if let Some(k) = self.slot.key() {
            return format!("{} API key", k.target().label);
        }
        if self.slot.chatgpt().is_some() {
            return "Sign in with ChatGPT".into();
        }
        if self.slot.gateway().is_some() {
            return "Sign in through the gateway".into();
        }
        if self.slot.mcp().is_some() {
            return "Add an MCP server".into();
        }
        if let Some(f) = self.slot.mcp_login() {
            return mcp::login_title(&f.name);
        }
        if self.slot.web().is_some() {
            return "Web search".into();
        }
        match &self.screen {
            Some(Panel::List(l)) => l.common.title.clone(),
            _ => "Log in".into(),
        }
    }

    /// A typed line's panel: a key is masked, a command shown as typed, a wizard's text and a custom field as they are.
    fn typed_panel(&self, t: &Typed) -> Panel {
        let title = t.note.clone().unwrap_or_else(|| self.flow_title());
        let value = &t.value;
        match t.input {
            Input::Key => login::paste(&title.replace(" API key", ""), value, None),
            Input::Command => login::command(&title.replace(" API key", ""), value, None),
            Input::Text => mcp::text("Add an MCP server", &t.label, value, "", None),
            Input::CustomText | Input::CustomKey => custom::text(&title, &t.label, value, None),
            Input::RoleName | Input::RoleDescription | Input::FailoverThreshold | Input::SetName => {
                self.models_field(t.input, &t.label, value)
            }
        }
    }

    /// The header's host, the status line and the title are the panel's own, whatever screen it is.
    fn decorate(&self, mut p: Panel) -> Panel {
        let (common, host) = match &mut p {
            Panel::Loading(c) => (c, self.host.clone()),
            Panel::List(l) => (&mut l.common, self.host.clone()),
            Panel::Field(f) => {
                f.buttons.focus = self.button_focus;
                (&mut f.common, self.host.clone())
            }
            Panel::Link(l) => {
                l.focus = self.button_focus;
                (&mut l.common, self.host.clone())
            }
            #[cfg(feature = "shots")]
            Panel::Facts(f) => (&mut f.common, self.host.clone()),
            Panel::Form(f) => (&mut f.common, self.host.clone()),
            Panel::Diff(f) => {
                f.buttons.focus = self.button_focus;
                (&mut f.common, self.host.clone())
            }
        };
        if common.host.is_none() {
            common.host = host;
        }
        if common.status.is_none() {
            common.status = self.status.clone();
        }
        p
    }
}

/// Opens a sign-in link in the browser, when the window may (`OpenUrl::allowed`), through the platform (which does
/// not make the UI thread wait). False when it was not opened.
pub fn open_link(url: &OpenUrl, cx: &mut gpui::App) -> bool {
    if !url.allowed() {
        return false;
    }
    cx.open_url(&url.url);
    true
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_context_trust;
#[cfg(test)]
mod tests_mcp;
#[cfg(test)]
mod tests_memory;
#[cfg(test)]
mod tests_models;
#[cfg(test)]
mod tests_pickers;
