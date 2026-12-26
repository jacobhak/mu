//! The pickers and dialogs drawn in place of the composer, and what a key does inside each.
//! A key never reaches into the app: it either keeps the overlay open, closes it, or hands the
//! app an `OverlayEvent` saying what the user chose.

use std::collections::HashSet;
use std::path::PathBuf;

use crossterm::event::KeyEvent;
use tokio::sync::oneshot;

use crate::host::sessions::AttachTarget;
use crate::keymap::{self, Keymap, KeymapExt as _};
use crate::panels::doc_review::{DocReview, ReviewResult};
use crate::panels::jobs_panel::{JobsPanel, JobsResult};
use crate::panels::model_roles::{RoleEditor, RoleEditorAction};
use crate::panels::reply::{ReplyPicker, ReplyResult};
use crate::panels::theme_picker::{ThemeAction, ThemePicker};
use crate::panels::usage::UsagePanel;
use crate::term::input::key_of;
use crate::widgets::frame::free_rows;
use crate::widgets::picker::{HasSelect, Pick, Picker};
use crate::widgets::select::{Select, SelectResult, SelectView};
use mu_base::events::{ActionChoice, Answer, AskQuestion};
use mu_base::model_config::RoleMeta;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_front::approve::ApproveState;
use mu_front::ask::AskState;
use mu_front::dialogs::Said;
use mu_front::dialogs::{Dialog, Pending};

pub use mu_front::flow::key::KeyOption;
pub use mu_front::host::keys::LoginTarget;

/// A row of the `/mcp` server list.
#[derive(Clone, Debug, PartialEq)]
pub enum McpRow {
    Server(String),
    Add,
    Import,
}

/// What a custom-endpoint panel picker answered.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelPick {
    /// The row chosen, or `None` when the picker was dismissed.
    Row(Option<usize>),
    /// The text typed into the panel's free-text field.
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpAction {
    Enable,
    Disable,
    Reconnect,
    Test,
    Login,
    Remove,
}

/// Which `/mcp` picker this is, with what its rows stand for.
#[derive(Clone, Debug, PartialEq)]
pub enum McpPick {
    Servers(Vec<McpRow>),
    Actions(String, Vec<McpAction>),
    /// Remove this server? Row 0 confirms.
    ConfirmRemove(String),
    /// A step of the `/mcp add` wizard.
    Wizard,
}

/// What a row of a first-task setup step does.
#[derive(Clone, Debug, PartialEq)]
pub enum SetupPick {
    Mode(mu_base::permissions::PermissionMode),
    Import {
        source: String,
        preview: String,
    },
    SkipImport,
    Mcp {
        row: usize,
        name: String,
        preview: String,
    },
    SkipMcp,
    /// Sign in, to this provider when its row is not in the sign-in list.
    SignIn(Option<String>),
    ChooseModel,
    Retry,
    Later,
    UseModel {
        selector: String,
        save: bool,
    },
}

/// A row of the `/memory` picker.
#[derive(Clone, Debug, PartialEq)]
pub enum MemoryPick {
    /// A memory file (the user's, this repository's, or a note), opened in `$EDITOR`.
    File(PathBuf),
    History,
}

pub enum Overlay {
    /// The models to switch to; each row carries its id or `@role`.
    Model {
        pick: Picker<String>,
        request: u64,
        /// `None` when the host cannot hide models.
        hidden: Option<HiddenModels>,
    },
    ModelRoles {
        st: Box<RoleEditor>,
    },
    /// What can be logged into: the key rows, ChatGPT, custom endpoints, then MCP servers that need auth.
    Login {
        pick: Picker<LoginTarget>,
    },
    /// The API-key picker for `provider`: the options it offers.
    KeyChoice {
        pick: Picker<KeyOption>,
        provider: String,
    },
    /// `/logout`: the stored API keys that can be removed, by provider.
    Logout {
        pick: Picker<String>,
    },
    /// A `/mcp` picker: the server list, a server's actions, or a wizard step.
    Mcp {
        sel: Select,
        pick: McpPick,
    },
    /// A step of the `/web` setup wizard.
    Web {
        sel: Select,
    },
    /// A `/dependencies` screen or plan confirmation.
    Dependencies {
        sel: Select,
        confirming: bool,
    },
    /// A screen of the custom-endpoint panel.
    Custom {
        sel: Select,
    },
    /// `/modelset`: the model sets, to switch to one.
    ModelSet {
        pick: Picker<String>,
    },
    /// The offer to copy omp's or pi's setup: a row per tool in `sources`, then "Not now".
    ModelImport {
        sel: Select,
        sources: Vec<String>,
    },
    /// A step of first-task setup.
    Onboarding {
        sel: Select,
        picks: Vec<SetupPick>,
    },
    /// The startup offer to trust a project's MCP servers: each file, its digest and its server names.
    McpTrust {
        sel: Select,
        files: Vec<(PathBuf, String, Vec<String>)>,
    },
    /// The offer to trust the directories that `@`-imports of context files were refused from.
    ContextTrust {
        sel: Select,
        dirs: Vec<PathBuf>,
    },
    MoveSession {
        sel: Select,
        request: crate::app::MoveRequest,
        path: String,
        cwd: PathBuf,
    },
    Session {
        pick: Picker<PathBuf>,
    },
    /// The repository's parked plans, by id.
    Plans {
        pick: Picker<String>,
        /// Chosen plans are delivered, not opened.
        deliver: bool,
    },
    /// `/rewind`: the prompts and replies to go back to, by session entry.
    Rewind {
        pick: Picker<String>,
    },
    /// A question, or the review after the last one. Boxed: the largest variant.
    Ask(Box<AskState>),
    /// A tool call waiting for approval.
    Approve(Box<ApproveState>),
    Review {
        review: Box<DocReview>,
        reply: Option<oneshot::Sender<ActionChoice>>,
    },
    Copy {
        pick: Picker<String>,
    },
    /// `/open` with no argument: files the agent recently touched or mentioned, by path.
    Open {
        pick: Picker<String>,
    },
    /// Pick parts of the last reply to quote into the composer.
    Reply {
        st: Box<ReplyPicker>,
    },
    /// This session's background jobs.
    Jobs {
        st: Box<JobsPanel>,
    },
    Usage {
        st: Box<UsagePanel>,
    },
    /// `/memory`: the memory files and notes, then the history. Empty while the list loads.
    Memory {
        pick: Picker<MemoryPick>,
    },
    /// `/memory` history: the commits, newest first, by sha.
    MemoryLog {
        pick: Picker<String>,
    },
    /// `/theme`: the themes, previewed on the screen as the highlight moves.
    Theme {
        st: ThemePicker,
    },
}

/// The models the session picker leaves out, and whether it lists them anyway.
pub struct HiddenModels {
    pub ids: HashSet<String>,
    pub shown: bool,
}

type Outcome = (Option<Overlay>, Option<OverlayEvent>);

/// Runs a key on a picker whose choice is one value: the overlay stays while it is pending, and a
/// choice closes it with the event made from the value.
fn pick_one<T: Clone>(
    mut pick: Picker<T>,
    k: KeyEvent,
    keep: impl FnOnce(Picker<T>) -> Overlay,
    event: impl FnOnce(T) -> OverlayEvent,
    km: &Keymap,
) -> Outcome {
    match pick.on_key(k, km) {
        Pick::Pending => (Some(keep(pick)), None),
        Pick::Chosen(value) => (None, value.map(event)),
        Pick::Dismissed => (None, None),
    }
}

/// The `Select` of every overlay that is a picker, as a shared or a mutable reference (`$m` is `sel`
/// or `sel_mut`). The overlays that are not a plain `Select` are answered by the caller first.
macro_rules! picker_select {
    ($ov:expr, $m:ident) => {
        match $ov {
            Overlay::Model { pick, .. } => Some(pick.$m()),
            Overlay::Login { pick } => Some(pick.$m()),
            Overlay::KeyChoice { pick, .. } => Some(pick.$m()),
            Overlay::Logout { pick } => Some(pick.$m()),
            Overlay::ModelSet { pick } => Some(pick.$m()),
            Overlay::Session { pick } => Some(pick.$m()),
            Overlay::Plans { pick, .. } => Some(pick.$m()),
            Overlay::Rewind { pick } => Some(pick.$m()),
            Overlay::Copy { pick } => Some(pick.$m()),
            Overlay::Open { pick } => Some(pick.$m()),
            Overlay::Memory { pick } => Some(pick.$m()),
            Overlay::MemoryLog { pick } => Some(pick.$m()),
            Overlay::Theme { st } => Some(st.$m()),
            Overlay::Mcp { sel, .. }
            | Overlay::Custom { sel }
            | Overlay::Web { sel }
            | Overlay::Dependencies { sel, .. }
            | Overlay::ModelImport { sel, .. }
            | Overlay::Onboarding { sel, .. }
            | Overlay::McpTrust { sel, .. }
            | Overlay::ContextTrust { sel, .. }
            | Overlay::MoveSession { sel, .. } => Some(sel.$m()),
            Overlay::ModelRoles { .. }
            | Overlay::Ask(_)
            | Overlay::Approve(_)
            | Overlay::Review { .. }
            | Overlay::Reply { .. }
            | Overlay::Jobs { .. }
            | Overlay::Usage { .. } => None,
        }
    };
}

/// What the user chose; the app carries it out.
pub enum OverlayEvent {
    /// An ask or an approval was answered here.
    Answered(Said),
    /// The user asked to open an ask option's artifact in the system's app.
    OpenArtifact(mu_base::events::Artifact),
    /// Switch this session to the model.
    SetModel(String),
    /// Hide this row from the session picker, or restore it.
    SetModelExcluded {
        id: String,
        excluded: bool,
    },
    /// Rebuild the session picker for this request.
    ReloadModels(u64),
    LoadRoleModels,
    SaveThreshold {
        threshold: String,
    },
    SaveRole {
        set: String,
        role: String,
        value: Option<String>,
        /// A custom role's `[roles.<name>]` settings; `None` for a role mu uses itself.
        meta: Option<RoleMeta>,
        chain: Vec<String>,
    },
    /// Remove a custom role from this set and its `[roles.<name>]` settings.
    DeleteRole {
        set: String,
        role: String,
    },
    Login(LoginTarget),
    /// The API-key picker chose this for `provider` (`Cancel` when it was dismissed).
    Key {
        provider: String,
        choice: KeyOption,
    },
    /// Remove the stored API key of this provider.
    Logout(String),
    /// A `/mcp` picker closed: the row chosen, or `None` when dismissed.
    Mcp(McpPick, Option<usize>),
    /// A `/web` wizard picker closed: the row chosen, or `None` when dismissed.
    Web(Option<usize>),
    /// A `/dependencies` picker or confirmation closed.
    Dependency(Option<usize>, bool),
    /// A step of the custom-endpoint panel: the row chosen, the text typed into a field, or
    /// `None` when it was dismissed.
    Custom(PanelPick),
    /// Switch to this model set.
    ModelSet(String),
    /// The import offer: the tool to copy from, or `None` for "Not now".
    ModelImport(Option<String>),
    /// A first-task setup step closed: the row chosen, or `None` when dismissed.
    Onboarding(Option<SetupPick>),
    /// The MCP trust offer: `true` to trust these files as they were shown.
    McpTrust(bool, Vec<(PathBuf, String, Vec<String>)>),
    /// The `@`-import trust offer: `true` to trust these directories.
    ContextTrust(bool, Vec<PathBuf>),
    MoveSession {
        request: crate::app::MoveRequest,
        path: String,
        cwd: PathBuf,
    },
    Copy(Option<String>),
    /// Open this file of the agent's machine (`/open <path>`).
    Open(String),
    /// Insert these blockquotes at the end of the composer.
    Quote(Vec<String>),
    Resume(PathBuf),
    /// Go back to before the prompt in this session entry.
    Rewind(String),
    /// Copy the document text.
    CopyDoc(String),
    /// Edit the document file; the overlay stays up and reloads it afterwards.
    EditDoc(PathBuf),
    /// The review was dismissed; `cancel_turn` also cancels the running turn.
    ReviewCancelled {
        cancel_turn: bool,
        notice: String,
    },
    /// A parked plan was chosen from the list.
    OpenPlan(String),
    /// A parked plan was chosen to be delivered.
    DeliverPlan(String),
    /// Cancel one running job by id, or all of them.
    KillJobs(Option<String>),
    /// Message a live session (`mu notify`).
    NotifySession {
        session: PathBuf,
        text: String,
    },
    /// Stop a live session; `pid` and `started` say which run the user saw.
    StopSession {
        session: PathBuf,
        pid: u32,
        started: String,
        kind: String,
    },
    /// Ask an interactive mu to exit (confirmed in the panel).
    TerminateSession {
        session: PathBuf,
        pid: u32,
        started: String,
    },
    /// Run a session source's `stop`, `cancel` or `notify` for an agent on another host.
    RemoteAction {
        host: String,
        id: String,
        action: &'static str,
        text: Option<String>,
    },
    /// Take over a `-p` run: the panel closes and `mu take` runs on the terminal.
    TakeSession(PathBuf),
    /// Join a session on another host: the panel closes and `mu --attach COMMAND` runs on the terminal.
    AttachSession(AttachTarget),
    /// Forward the job's listening ports and open the first one; an empty `ports` says so.
    OpenPorts {
        job: String,
        ports: Vec<u16>,
    },
    /// Open a memory file in `$EDITOR`.
    MemoryOpen(PathBuf),
    /// Load the memory history.
    MemoryHistory,
    /// Show a commit's message and diff.
    MemoryShow(String),
    /// Revert a commit.
    MemoryRevert(String),
    /// Keep this theme (a `[theme] source`) and save it to config.toml.
    SetTheme(String),
}

impl Dialog for Overlay {
    fn holds_screen(&self) -> bool {
        matches!(self, Overlay::Approve(_) | Overlay::Ask(_) | Overlay::Review { .. })
    }

    fn holds_reply(&self) -> bool {
        matches!(self, Overlay::Ask(_) | Overlay::Review { .. })
    }

    fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    fn request_gone(&self) -> bool {
        Overlay::request_gone(self)
    }

    fn approval(request: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) -> Self {
        Overlay::Approve(Box::new(ApproveState::new(request, reply)))
    }

    fn is_approval(&self) -> bool {
        matches!(self, Overlay::Approve(_))
    }

    fn into_pending(self) -> Option<Pending> {
        match self {
            Overlay::Approve(a) => a.into_pending(),
            _ => None,
        }
    }
}

fn ask_outcome((a, said): (Option<AskState>, Option<Said>)) -> Outcome {
    (a.map(|a| Overlay::Ask(Box::new(a))), said.map(OverlayEvent::Answered))
}

fn approve_outcome((a, said): (Option<ApproveState>, Option<Said>)) -> Outcome {
    (a.map(|a| Overlay::Approve(Box::new(a))), said.map(OverlayEvent::Answered))
}

impl Overlay {
    /// An ask: its questions, answered one by one, then the review (after two or more).
    #[cfg(test)]
    pub fn new_ask(qs: Vec<AskQuestion>, reply: oneshot::Sender<Option<Vec<Answer>>>) -> Overlay {
        Overlay::Ask(Box::new(AskState::new(qs, reply)))
    }

    /// An ask: its questions, answered one by one, then the review (after two or more). Of an agent on another
    /// machine when `remote`: its files are named but not opened from here.
    pub fn new_ask_on(qs: Vec<AskQuestion>, reply: oneshot::Sender<Option<Vec<Answer>>>, remote: bool) -> Overlay {
        Overlay::Ask(Box::new(AskState::new(qs, reply).with_remote(remote)))
    }

    /// A dialog whose request is gone: the agent answered it elsewhere or no longer has it.
    pub fn request_gone(&self) -> bool {
        match self {
            Overlay::Approve(a) => a.reply_closed(),
            Overlay::Ask(a) => a.reply_closed(),
            Overlay::Review { reply, .. } => reply.as_ref().is_some_and(|r| r.is_closed()),
            _ => false,
        }
    }

    /// The picker inside this overlay, for everything but the plan review.
    pub fn select(&self) -> Option<&Select> {
        match self {
            Overlay::ModelRoles { st } => Some(st.select()),
            Overlay::Ask(a) => Some(a.select()),
            Overlay::Approve(a) => Some(a.select()),
            other => picker_select!(other, sel),
        }
    }

    pub fn select_mut(&mut self) -> Option<&mut Select> {
        match self {
            Overlay::ModelRoles { st } => Some(st.select_mut()),
            Overlay::Ask(a) => Some(a.select_mut()),
            Overlay::Approve(a) => Some(a.select_mut()),
            other => picker_select!(other, sel_mut),
        }
    }

    /// The overlay's lines (a blank row first) and the cursor within them. `used` is how many
    /// rows the transcript and status already take; the plan review fits itself to what is left.
    pub fn render(
        &mut self,
        w: usize,
        rows: usize,
        used: usize,
        km: &Keymap,
    ) -> (Vec<crate::text::line::Line>, (usize, usize)) {
        let (body, cur) = match self {
            Overlay::Review { review, .. } => review.render(w, free_rows(rows, used), km),
            Overlay::Reply { st } => st.render(w, free_rows(rows, used), km),
            Overlay::Jobs { st } => st.render(w, free_rows(rows, used), std::time::SystemTime::now(), km),
            Overlay::Usage { st } => st.render(w, free_rows(rows, used), jiff::Timestamp::now().as_millisecond()),
            Overlay::Dependencies { sel, confirming: true } => sel.render(w, free_rows(rows, used), km),
            Overlay::Ask(a) => {
                let avail = free_rows(rows, used);
                if w < 4 || avail < 6 || a.on_review() {
                    a.select().render(w, avail, km)
                } else {
                    use crate::text::line::{dim, span, styled};
                    let (body, cur, hint) = a.select().render_with_hint(w - 2, avail - 2, km);
                    let legend = if a.question().context.as_ref().is_some_and(|c| !c.trim().is_empty()) && w >= 22 {
                        " PgUp/PgDn context "
                    } else {
                        ""
                    };
                    let mut framed = vec![styled(format!("╭{legend}{}╮", "─".repeat(w - 2 - legend.len())), |_| dim())];
                    for mut line in body {
                        let padding = (w - 2).saturating_sub(crate::text::line::line_width(&line));
                        line.insert(0, span("│", dim()));
                        line.push(span(format!("{}│", " ".repeat(padding)), dim()));
                        framed.push(line);
                    }
                    framed.push(styled(format!("╰{}╯", "─".repeat(w - 2)), |_| dim()));
                    if let Some(hint) = hint {
                        framed.push(hint);
                    }
                    (framed, (cur.0 + 1, cur.1 + 1))
                }
            }
            other => match other.select() {
                Some(sel) => sel.render(w, ((rows / 2).max(6).saturating_sub(2)).min(free_rows(rows, used)).max(3), km),
                None => (Vec::new(), (0, 0)),
            },
        };
        let mut framed: Vec<crate::text::line::Line> = vec![Vec::new()];
        framed.extend(body);
        (framed, (cur.0 + 1, cur.1))
    }

    pub fn on_paste(&mut self, s: &str) {
        match self {
            Overlay::Review { review, .. } => review.on_paste(s),
            Overlay::Jobs { st } => st.on_paste(s),
            other => {
                if let Some(sel) = other.select_mut() {
                    sel.on_paste(s);
                }
            }
        }
    }

    /// Handles one key. Returns the overlay if it stays open, and what the user chose, if anything.
    pub fn on_key(self, k: KeyEvent, km: &Keymap) -> (Option<Overlay>, Option<OverlayEvent>) {
        match self {
            Overlay::Model { pick, request, mut hidden } => {
                if let Some(h) = &mut hidden {
                    if km.hit_event(&keymap::OVERLAY_MODEL_SHOW_HIDDEN, &k) {
                        h.shown = !h.shown;
                        return (
                            Some(Overlay::Model { pick, request, hidden }),
                            Some(OverlayEvent::ReloadModels(request)),
                        );
                    }
                    if km.hit_event(&keymap::OVERLAY_MODEL_HIDE, &k) {
                        let ev = pick
                            .highlighted()
                            .map(|id| OverlayEvent::SetModelExcluded { id: id.clone(), excluded: !h.ids.contains(id) });
                        return (Some(Overlay::Model { pick, request, hidden }), ev);
                    }
                }
                pick_one(pick, k, |pick| Overlay::Model { pick, request, hidden }, OverlayEvent::SetModel, km)
            }
            Overlay::ModelRoles { mut st } => match st.on_key(k, km) {
                RoleEditorAction::Pending => (Some(Overlay::ModelRoles { st }), None),
                RoleEditorAction::Close => (None, None),
                RoleEditorAction::RequestModels => {
                    (Some(Overlay::ModelRoles { st }), Some(OverlayEvent::LoadRoleModels))
                }
                RoleEditorAction::SaveThreshold { threshold } => {
                    (Some(Overlay::ModelRoles { st }), Some(OverlayEvent::SaveThreshold { threshold }))
                }
                RoleEditorAction::Save { set, role, value, meta, chain } => {
                    (Some(Overlay::ModelRoles { st }), Some(OverlayEvent::SaveRole { set, role, value, meta, chain }))
                }
                RoleEditorAction::Delete { set, role } => {
                    (Some(Overlay::ModelRoles { st }), Some(OverlayEvent::DeleteRole { set, role }))
                }
            },
            Overlay::Login { pick } => pick_one(pick, k, |pick| Overlay::Login { pick }, OverlayEvent::Login, km),
            Overlay::KeyChoice { mut pick, provider } => match pick.on_key(k, km) {
                Pick::Pending => (Some(Overlay::KeyChoice { pick, provider }), None),
                Pick::Chosen(choice) => {
                    (None, Some(OverlayEvent::Key { provider, choice: choice.unwrap_or(KeyOption::Cancel) }))
                }
                Pick::Dismissed => (None, Some(OverlayEvent::Key { provider, choice: KeyOption::Cancel })),
            },
            Overlay::Logout { pick } => pick_one(pick, k, |pick| Overlay::Logout { pick }, OverlayEvent::Logout, km),
            Overlay::Mcp { mut sel, pick } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::Mcp { sel, pick }), None),
                SelectResult::Chosen(i) => (None, Some(OverlayEvent::Mcp(pick, i.first().copied()))),
                _ => (None, Some(OverlayEvent::Mcp(pick, None))),
            },
            Overlay::Web { mut sel } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::Web { sel }), None),
                SelectResult::Chosen(i) => (None, Some(OverlayEvent::Web(i.first().copied()))),
                _ => (None, Some(OverlayEvent::Web(None))),
            },
            Overlay::Dependencies { mut sel, confirming } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::Dependencies { sel, confirming }), None),
                SelectResult::Chosen(i) => (None, Some(OverlayEvent::Dependency(i.first().copied(), confirming))),
                _ => (None, Some(OverlayEvent::Dependency(None, confirming))),
            },
            Overlay::Custom { mut sel } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::Custom { sel }), None),
                SelectResult::Chosen(i) => (None, Some(OverlayEvent::Custom(PanelPick::Row(i.first().copied())))),
                SelectResult::Text(t) => (None, Some(OverlayEvent::Custom(PanelPick::Text(t)))),
                _ => (None, Some(OverlayEvent::Custom(PanelPick::Row(None)))),
            },
            Overlay::ModelSet { pick } => {
                pick_one(pick, k, |pick| Overlay::ModelSet { pick }, OverlayEvent::ModelSet, km)
            }
            Overlay::ModelImport { mut sel, sources } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::ModelImport { sel, sources }), None),
                SelectResult::Chosen(i) => {
                    let source = i.first().and_then(|i| sources.get(*i)).cloned();
                    (None, Some(OverlayEvent::ModelImport(source)))
                }
                _ => (None, Some(OverlayEvent::ModelImport(None))),
            },
            Overlay::Onboarding { mut sel, picks } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::Onboarding { sel, picks }), None),
                SelectResult::Chosen(i) => {
                    let pick = i.first().and_then(|i| picks.get(*i)).cloned();
                    (None, Some(OverlayEvent::Onboarding(pick)))
                }
                _ => (None, Some(OverlayEvent::Onboarding(None))),
            },
            Overlay::McpTrust { mut sel, files } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::McpTrust { sel, files }), None),
                SelectResult::Chosen(i) => (None, Some(OverlayEvent::McpTrust(i.first() == Some(&0), files))),
                _ => (None, Some(OverlayEvent::McpTrust(false, files))),
            },
            Overlay::ContextTrust { mut sel, dirs } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::ContextTrust { sel, dirs }), None),
                SelectResult::Chosen(i) => (None, Some(OverlayEvent::ContextTrust(i.first() == Some(&0), dirs))),
                _ => (None, Some(OverlayEvent::ContextTrust(false, dirs))),
            },
            Overlay::MoveSession { mut sel, request, path, cwd } => match sel.on_term_key(k, km) {
                SelectResult::Pending => (Some(Overlay::MoveSession { sel, request, path, cwd }), None),
                SelectResult::Chosen(i) if i.as_slice() == [1] => {
                    (None, Some(OverlayEvent::MoveSession { request, path, cwd }))
                }
                _ => (None, None),
            },
            Overlay::Copy { mut pick } => match pick.on_key(k, km) {
                Pick::Pending => (Some(Overlay::Copy { pick }), None),
                Pick::Chosen(text) => (None, Some(OverlayEvent::Copy(text))),
                Pick::Dismissed => (None, None),
            },
            Overlay::Open { pick } => pick_one(pick, k, |pick| Overlay::Open { pick }, OverlayEvent::Open, km),
            Overlay::Reply { mut st } => match st.on_key(k, km) {
                ReplyResult::Pending => (Some(Overlay::Reply { st }), None),
                ReplyResult::Close => (None, None),
                ReplyResult::Quote(q) => (None, Some(OverlayEvent::Quote(q))),
            },
            Overlay::Usage { mut st } => (st.on_key(k).then_some(Overlay::Usage { st }), None),
            Overlay::Jobs { mut st } => match st.on_key(k, km) {
                JobsResult::Pending => (Some(Overlay::Jobs { st }), None),
                JobsResult::Close => (None, None),
                JobsResult::Kill(id) => (Some(Overlay::Jobs { st }), Some(OverlayEvent::KillJobs(id))),
                JobsResult::Notify { session, text } => {
                    (Some(Overlay::Jobs { st }), Some(OverlayEvent::NotifySession { session, text }))
                }
                JobsResult::Stop { session, pid, started, kind } => {
                    (Some(Overlay::Jobs { st }), Some(OverlayEvent::StopSession { session, pid, started, kind }))
                }
                JobsResult::Terminate { session, pid, started } => {
                    (Some(Overlay::Jobs { st }), Some(OverlayEvent::TerminateSession { session, pid, started }))
                }
                JobsResult::RemoteAction { host, id, action, text } => {
                    (Some(Overlay::Jobs { st }), Some(OverlayEvent::RemoteAction { host, id, action, text }))
                }
                JobsResult::Take { session } => (None, Some(OverlayEvent::TakeSession(session))),
                JobsResult::Attach { target } => (None, Some(OverlayEvent::AttachSession(target))),
                JobsResult::OpenPorts { job, ports } => {
                    (Some(Overlay::Jobs { st }), Some(OverlayEvent::OpenPorts { job, ports }))
                }
            },
            Overlay::Theme { mut st } => match st.on_key(k, km) {
                ThemeAction::Pending => (Some(Overlay::Theme { st }), None),
                ThemeAction::Chosen(source) => (None, Some(OverlayEvent::SetTheme(source))),
                ThemeAction::Close => (None, None),
            },
            Overlay::Session { pick } => pick_one(pick, k, |pick| Overlay::Session { pick }, OverlayEvent::Resume, km),
            Overlay::Rewind { pick } => pick_one(pick, k, |pick| Overlay::Rewind { pick }, OverlayEvent::Rewind, km),
            Overlay::Plans { pick, deliver } => pick_one(
                pick,
                k,
                |pick| Overlay::Plans { pick, deliver },
                |id| if deliver { OverlayEvent::DeliverPlan(id) } else { OverlayEvent::OpenPlan(id) },
                km,
            ),
            Overlay::Memory { pick } => pick_one(
                pick,
                k,
                |pick| Overlay::Memory { pick },
                |p| match p {
                    MemoryPick::File(path) => OverlayEvent::MemoryOpen(path),
                    MemoryPick::History => OverlayEvent::MemoryHistory,
                },
                km,
            ),
            Overlay::MemoryLog { mut pick } => {
                // `r` is the revert key unless the filter holds text, which then takes it.
                if km.hit_event(&keymap::OVERLAY_REVERT, &k) && !pick.sel.is_filtering() {
                    let ev = pick.highlighted().cloned().map(OverlayEvent::MemoryRevert);
                    return (Some(Overlay::MemoryLog { pick }), ev);
                }
                match pick.on_key(k, km) {
                    Pick::Pending => (Some(Overlay::MemoryLog { pick }), None),
                    Pick::Chosen(sha) => (Some(Overlay::MemoryLog { pick }), sha.map(OverlayEvent::MemoryShow)),
                    Pick::Dismissed => (None, None),
                }
            }
            Overlay::Review { mut review, mut reply } => match review.on_key(k, km) {
                ReviewResult::Pending => (Some(Overlay::Review { review, reply }), None),
                ReviewResult::Copy => {
                    let text = review.content().to_string();
                    (Some(Overlay::Review { review, reply }), Some(OverlayEvent::CopyDoc(text)))
                }
                ReviewResult::Edit => {
                    let ev = review.file.clone().map(OverlayEvent::EditDoc);
                    (Some(Overlay::Review { review, reply }), ev)
                }
                ReviewResult::Cancelled => {
                    let notice = std::mem::take(&mut review.cancel_notice);
                    (None, Some(OverlayEvent::ReviewCancelled { cancel_turn: review.cancel_turn, notice }))
                }
                ReviewResult::Decided(d) => {
                    if let Some(r) = reply.take() {
                        let _ = r.send(d);
                    }
                    (None, None)
                }
            },
            Overlay::Ask(a) => {
                let (mut rest, said) = match key_of(&k) {
                    Some(key) => a.key(key, km),
                    None => (Some(*a), None),
                };
                match rest.as_mut().and_then(AskState::take_open) {
                    Some(artifact) => {
                        (rest.map(|a| Overlay::Ask(Box::new(a))), Some(OverlayEvent::OpenArtifact(artifact)))
                    }
                    None => ask_outcome((rest, said)),
                }
            }
            Overlay::Approve(a) => approve_outcome(match key_of(&k) {
                Some(key) => a.key(key, km),
                None => (Some(*a), None),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::select::Item;
    use crossterm::event::KeyCode;
    use mu_base::events::AskOption;
    use mu_front::ask::ask_select;
    use mu_testutil::key;

    fn km() -> Keymap {
        Keymap::defaults()
    }

    fn items(labels: &[&str]) -> Vec<Item> {
        labels.iter().map(|l| Item { label: l.to_string(), detail: String::new() }).collect()
    }

    fn rows<T: Clone>(title: &str, rows: &[(&str, T)]) -> Picker<T> {
        let rows = rows.iter().map(|(l, v)| (items(&[*l]).remove(0), v.clone())).collect();
        Picker::from_rows(rows, |items| Select::new(title, items))
    }

    #[test]
    fn model_picker_switches_only_and_model_roles_expose_the_editor_select() {
        let pick = rows("m", &[("a/x", "a/x".into()), ("@smol", "@smol".into())]);
        let ov = Overlay::Model { pick, request: 9, hidden: None };
        let (rest, event) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none());
        assert!(matches!(event, Some(OverlayEvent::SetModel(id)) if id == "a/x"));

        let role = mu_base::roles::RoleView {
            name: "task".into(),
            purpose: "subagents".into(),
            used_by: "Agents".into(),
            value: None,
            fallback: None,
            unset: "uses session".into(),
            agents: vec![],
            description: None,
            fallbacks: Vec::new(),
            delegate: false,
            custom: false,
            other_sets: Vec::new(),
        };
        let st =
            crate::panels::model_roles::RoleEditor::new("main".into(), "models.toml".into(), vec![role], None).unwrap();
        let mut ov = Overlay::ModelRoles { st: Box::new(st) };
        assert!(ov.select().is_some());
        assert!(ov.select_mut().is_some());
        assert!(ov.on_key(key(KeyCode::Enter), &km()).1.is_none(), "enter opens edit, not assignment");
    }

    #[test]
    fn a_grant_with_nothing_to_scope_it_is_named_by_its_tool() {
        let req = |patterns: &[&str]| ApprovalRequest {
            tool: "mcp__x__y".into(),
            call_id: "c".into(),
            title: "mcp__x__y".into(),
            reason: "ask mode: mcp__x__y needs approval".into(),
            body: String::new(),
            from: None,
            grant: Some(mu_base::permissions::Grant {
                tool: "mcp__x__y".into(),
                patterns: patterns.iter().map(|p| p.to_string()).collect(),
                wider: Vec::new(),
            }),
            models: Vec::new(),
            secret: None,
        };
        let widths = ApproveState::widths(&req(&["*"]));
        assert_eq!(widths, [("every call of mcp__x__y".to_string(), vec!["*".to_string()])]);
        let widths = ApproveState::widths(&req(&["touch *"]));
        assert_eq!(widths[0].0, "what it asked for");
        assert!(ApproveState::widths(&req(&[])).is_empty(), "nothing to remember, no row");
    }

    #[test]
    fn typing_keeps_the_overlay_open_and_select_helpers_find_the_picker() {
        let ov = Overlay::Copy { pick: rows("c", &[("one", "1".to_string())]) };
        let (rest, ev) = ov.on_key(key(KeyCode::Char('o')), &km());
        assert!(ev.is_none());
        let mut rest = rest.expect("still open");
        assert!(rest.select().is_some() && rest.select_mut().is_some());
        rest.on_paste("ne");
        assert!(matches!(rest.on_key(key(KeyCode::Esc), &km()), (None, None)));
    }

    #[test]
    fn memory_picker_opens_a_file_or_loads_the_history() {
        let memory = || rows("m", &[("User", MemoryPick::File("/m/user.md".into())), ("History", MemoryPick::History)]);
        let ov = Overlay::Memory { pick: memory() };
        let (rest, ev) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none());
        assert!(matches!(ev, Some(OverlayEvent::MemoryOpen(p)) if p.to_str() == Some("/m/user.md")));
        let ov = Overlay::Memory { pick: memory() };
        let (rest, ev) = ov.on_key(key(KeyCode::Down), &km());
        assert!(ev.is_none());
        let (rest, ev) = rest.expect("still open").on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none() && matches!(ev, Some(OverlayEvent::MemoryHistory)));
    }

    #[test]
    fn memory_picker_closes_while_it_loads_on_enter() {
        let ov = Overlay::Memory { pick: Picker::placeholder(items(&["Loading…"]), |items| Select::new("m", items)) };
        assert!(matches!(ov.on_key(key(KeyCode::Enter), &km()), (None, None)));
    }

    #[test]
    fn memory_history_shows_a_commit_and_reverts_the_highlighted_one_on_r() {
        let ov = Overlay::MemoryLog { pick: rows("h", &[("one", "aaa".to_string()), ("two", "bbb".to_string())]) };
        let (rest, ev) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(matches!(ev, Some(OverlayEvent::MemoryShow(s)) if s == "aaa"));
        let (rest, ev) = rest.expect("the history stays open after a diff").on_key(key(KeyCode::Down), &km());
        assert!(ev.is_none());
        let (rest, ev) = rest.expect("still open").on_key(key(KeyCode::Char('r')), &km());
        assert!(matches!(ev, Some(OverlayEvent::MemoryRevert(s)) if s == "bbb"));
        let (rest, ev) = rest.expect("the history stays open after a revert").on_key(key(KeyCode::Char('o')), &km());
        assert!(ev.is_none(), "typing filters the list");
        let (rest, ev) = rest.expect("still open").on_key(key(KeyCode::Char('r')), &km());
        assert!(ev.is_none(), "with the filter holding text, r is typed into it");
        assert!(matches!(rest.expect("still open").on_key(key(KeyCode::Esc), &km()), (None, None)));
    }

    #[test]
    fn memory_revert_key_can_be_rebound() {
        let km = Keymap::with_overrides(&[("overlay", "memory_revert", &["f5"])]);
        let ov = Overlay::MemoryLog { pick: rows("h", &[("one", "aaa".to_string())]) };
        let (rest, ev) = ov.on_key(key(KeyCode::Char('r')), &km);
        assert!(ev.is_none(), "r is typed into the filter now");
        let ov = Overlay::MemoryLog { pick: rows("h", &[("one", "aaa".to_string())]) };
        let _ = rest;
        let (_, ev) = ov.on_key(key(KeyCode::F(5)), &km);
        assert!(matches!(ev, Some(OverlayEvent::MemoryRevert(s)) if s == "aaa"));
    }

    #[test]
    fn ask_picker_shows_the_highlighted_description_below_the_options() {
        let opt = |label: &str, d: Option<&str>| AskOption {
            label: label.into(),
            description: d.map(Into::into),
            preview: None,
            kind: None,
            artifact: None,
        };
        let q = AskQuestion {
            question: "Which?".into(),
            context: None,
            header: None,
            options: vec![opt("Yes", Some("apply the change now and run the tests afterwards")), opt("No", None)],
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        };
        let (lines, _) = ask_select(&q).render(40, 20, &km());
        let t: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert_eq!(t[1].trim_end(), "❯ Yes", "{t:?}");
        assert_eq!(t[2], "    apply the change now and run the", "{t:?}");
        assert_eq!(t[3], "    tests afterwards", "{t:?}");
        assert_eq!(t[4], "  No", "{t:?}");
    }

    #[test]
    fn ask_picker_shows_a_multi_line_question_in_full() {
        let q = AskQuestion {
            question: "Deploy the canary?\nstatus: 3 services green\nerrors: none in the last hour".into(),
            context: None,
            header: None,
            options: vec![
                AskOption { label: "Yes".into(), description: None, preview: None, kind: None, artifact: None },
                AskOption { label: "No".into(), description: None, preview: None, kind: None, artifact: None },
            ],
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        };
        let (lines, cur) = ask_select(&q).render(30, 20, &km());
        let t: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert_eq!(
            t[..3],
            ["Deploy the canary?", "status: 3 services green", "errors: none in the last hour"],
            "{t:?}"
        );
        assert!(t[3].starts_with("❯ Yes"), "no filter line: {t:?}");
        assert_eq!(cur, (3, 0));
        assert!(lines.iter().all(|l| crate::text::line::line_width(l) <= 30), "{t:?}");
    }

    #[test]
    fn ask_picker_shows_the_context_above_the_question() {
        let q = AskQuestion {
            question: "Keep the old API?".into(),
            context: Some("Three callers in `src/ui` still use `Foo::old`; removing it breaks the build.".into()),
            header: None,
            options: vec![
                AskOption { label: "Keep".into(), description: None, preview: None, kind: None, artifact: None },
                AskOption { label: "Remove".into(), description: None, preview: None, kind: None, artifact: None },
            ],
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        };
        let (lines, cur) = ask_select(&q).render(30, 20, &km());
        let t: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert_eq!(t[0], "Three callers in `src/ui`", "{t:?}");
        let q_at = t.iter().position(|l| l == "Keep the old API?").expect("question row");
        assert!(q_at >= 3, "the context comes first: {t:?}");
        assert_eq!(cur.0, q_at + 1, "{t:?}");
        assert!(lines.iter().all(|l| crate::text::line::line_width(l) <= 30), "{t:?}");
        let (lines, _) = ask_select(&q).render(30, 4, &km());
        let t: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert!(t.iter().any(|l| l == "Keep the old API?"), "short screens keep the question: {t:?}");
    }

    #[test]
    fn ask_context_scrolls_in_the_bordered_panel() {
        use crossterm::style::Attribute;

        let q = AskQuestion {
            context: Some((0..12).map(|i| format!("context {i}")).collect::<Vec<_>>().join("\n")),
            ..ask_q(&["Yes", "No"], false, false, None)
        };
        let (mut ov, _) = ask_ov(q);
        let (lines, _) = ov.render(40, 12, 0, &km());
        let text: Vec<_> = lines.iter().map(crate::text::line::line_text).collect();
        assert!(text.iter().any(|l| l.starts_with('╭')), "{text:?}");
        assert!(text.iter().any(|l| l.contains("context 0")), "{text:?}");
        assert!(text.iter().any(|l| l.contains('↕')), "{text:?}");
        assert!(text.iter().any(|l| l.contains("PgUp/PgDn")), "{text:?}");
        assert!(text.iter().any(|l| l.contains("❯ Yes")), "{text:?}");
        let context = lines.iter().flatten().find(|s| s.text.contains("context 0")).unwrap();
        assert!(!context.style.attributes.has(Attribute::Dim));
        let question = lines.iter().flatten().find(|s| s.text.contains("Q?")).unwrap();
        assert!(question.style.attributes.has(Attribute::Bold));
        for _ in 0..12 {
            ov = ov.on_key(key(KeyCode::PageDown), &km()).0.expect("still open");
        }
        let (lines, _) = ov.render(40, 12, 0, &km());
        let text: Vec<_> = lines.iter().map(crate::text::line::line_text).collect();
        assert!(text.iter().any(|l| l.contains("context 11")), "{text:?}");
        assert!(text.iter().any(|l| l.contains("Q?")), "{text:?}");
        assert!(text.iter().any(|l| l.contains("❯ Yes")), "{text:?}");
    }

    fn ask_ov(q: AskQuestion) -> (Overlay, oneshot::Receiver<Option<Vec<Answer>>>) {
        let (tx, rx) = oneshot::channel();
        (Overlay::new_ask(vec![q], tx), rx)
    }

    fn ask_q(labels: &[&str], multi: bool, confirm: bool, recommended: Option<usize>) -> AskQuestion {
        let options = labels.iter().map(|l| AskOption {
            label: l.to_string(),
            description: None,
            preview: None,
            kind: None,
            artifact: None,
        });
        AskQuestion {
            question: "Q?".into(),
            context: None,
            header: None,
            options: options.collect(),
            multi,
            recommended,
            confirm,
            skippable: false,
        }
    }

    fn with_artifacts(remote: bool) -> Overlay {
        use mu_base::events::{Artifact, ArtifactKind};
        let mut q = ask_q(&["Shot", "Page", "Plain"], false, false, None);
        let artifact = |kind, target: &str| Artifact {
            kind,
            target: target.into(),
            blob: String::new(),
            bytes: 0,
            mime_type: String::new(),
        };
        q.options[0].artifact = Some(artifact(ArtifactKind::Image, "/work/shot.png"));
        q.options[1].artifact = Some(artifact(ArtifactKind::Link, "https://example.com/page"));
        let (tx, _rx) = oneshot::channel();
        Overlay::new_ask_on(vec![q], tx, remote)
    }

    fn text_of(ov: &mut Overlay) -> String {
        let (lines, _) = ov.render(70, 30, 0, &km());
        lines.iter().map(crate::text::line::line_text).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_preview_names_the_artifact_and_o_opens_it_here() {
        let mut ov = with_artifacts(false);
        let text = text_of(&mut ov);
        assert!(text.contains("Image: /work/shot.png") && text.contains("Page: https://example.com/page"), "{text}");
        assert!(text.contains("o opens it") && text.contains("o open"), "{text}");
        let (rest, event) = ov.on_key(key(KeyCode::Char('o')), &km());
        assert!(matches!(&event, Some(OverlayEvent::OpenArtifact(a)) if a.target == "/work/shot.png"), "highlighted");
        let ov = rest.expect("the ask stays open");
        let (_, event) = press(ov, &[KeyCode::Down]).on_key(key(KeyCode::Char('o')), &km());
        assert!(matches!(&event, Some(OverlayEvent::OpenArtifact(a)) if a.target == "https://example.com/page"));
    }

    #[test]
    fn an_option_without_an_artifact_opens_nothing() {
        let ov = press(with_artifacts(false), &[KeyCode::Down, KeyCode::Down]);
        let (rest, event) = ov.on_key(key(KeyCode::Char('o')), &km());
        assert!(event.is_none() && rest.is_some());
    }

    #[test]
    fn in_a_remote_session_a_file_is_only_named_and_a_page_still_opens() {
        let mut ov = with_artifacts(true);
        let text = text_of(&mut ov);
        assert!(text.contains("/work/shot.png") && text.contains("on the agent's machine"), "{text}");
        let (rest, event) = ov.on_key(key(KeyCode::Char('o')), &km());
        assert!(event.is_none(), "the file is not on this machine");
        let (_, event) = press(rest.unwrap(), &[KeyCode::Down]).on_key(key(KeyCode::Char('o')), &km());
        assert!(matches!(event, Some(OverlayEvent::OpenArtifact(_))), "a URL is the same anywhere");
    }

    #[test]
    fn the_skip_row_answers_skipped_and_the_turn_goes_on() {
        let q = AskQuestion { skippable: true, ..ask_q(&["A", "B"], false, false, None) };
        let (ov, mut rx) = ask_ov(q.clone());
        let ov = press(ov, &[KeyCode::Down, KeyCode::Down, KeyCode::Down]);
        let (rest, _) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none());
        assert_eq!(answer(&mut rx), "[Skipped]");

        let (ov, mut rx) = ask_ov(AskQuestion { multi: true, ..q.clone() });
        let ov = press(ov, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Down, KeyCode::Down]);
        let (rest, _) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none());
        assert_eq!(answer(&mut rx), "[Skipped]", "Enter on the skip row wins over checked options");

        let (ov, mut rx) = ask_ov(ask_q(&["A", "B"], false, false, None));
        let ov = press(ov, &[KeyCode::Down, KeyCode::Down]);
        let (rest, _) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_some(), "the last row is the free-text one unless the question is skippable");
        assert!(rx.try_recv().is_err());
    }

    /// Feeds keys to an open ask, which must stay open.
    fn press(ov: Overlay, keys: &[KeyCode]) -> Overlay {
        keys.iter().fold(ov, |ov, k| ov.on_key(key(*k), &km()).0.expect("still open"))
    }

    fn typed(s: &str) -> Vec<KeyCode> {
        s.chars().map(KeyCode::Char).collect()
    }

    fn answer(rx: &mut oneshot::Receiver<Option<Vec<Answer>>>) -> String {
        let all = rx.try_recv().expect("replied").expect("answered");
        format!("{all:?}")
    }

    #[test]
    fn note_on_the_highlighted_option_is_submitted_with_it() {
        let (ov, mut rx) = ask_ov(ask_q(&["Skip", "Keep"], false, false, None));
        let ov = press(ov, &[KeyCode::Down, KeyCode::Right]);
        let ov = press(ov, &typed("tests later"));
        let (rest, ev) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none());
        match ev {
            Some(OverlayEvent::Answered(said)) => assert_eq!(said.answer, "Keep, with a note"),
            _ => panic!("the answer is reported"),
        }
        assert_eq!(answer(&mut rx), r#"[Noted { picks: ["Keep"], note: "tests later" }]"#);
    }

    #[test]
    fn esc_leaves_the_note_open_and_enter_without_text_picks_plainly() {
        let (ov, mut rx) = ask_ov(ask_q(&["Skip", "Keep"], false, false, None));
        let ov = press(ov, &[KeyCode::Right, KeyCode::Char('x'), KeyCode::Esc]);
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["Skip"])]"#);
    }

    #[test]
    fn multi_note_goes_with_the_list_of_picks() {
        let (ov, mut rx) = ask_ov(ask_q(&["X", "Y", "Z"], true, false, None));
        let ov = press(ov, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Char(' '), KeyCode::Tab]);
        let ov = press(ov, &typed("both"));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Noted { picks: ["X", "Y"], note: "both" }]"#);
    }

    #[test]
    fn confirm_answers_on_y_or_n_at_once() {
        let (ov, mut rx) = ask_ov(ask_q(&["Yes", "No"], false, true, None));
        assert!(ov.on_key(key(KeyCode::Char('n')), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["No"])]"#);
        let (ov, mut rx) = ask_ov(ask_q(&["Yes", "No"], false, true, None));
        assert!(ov.on_key(key(KeyCode::Char('Y')), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["Yes"])]"#);
    }

    #[test]
    fn confirm_enter_takes_the_recommended_side_and_defaults_to_yes() {
        let (ov, mut rx) = ask_ov(ask_q(&["Yes", "No"], false, true, None));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["Yes"])]"#);
        let (ov, mut rx) = ask_ov(ask_q(&["Yes", "No"], false, true, Some(1)));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["No"])]"#);
    }

    #[test]
    fn confirm_tab_adds_a_note_before_submitting() {
        let (ov, mut rx) = ask_ov(ask_q(&["Yes", "No"], false, true, None));
        let ov = press(ov, &[KeyCode::Down, KeyCode::Tab]);
        let ov = press(ov, &typed("because"));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Noted { picks: ["No"], note: "because" }]"#);
    }

    #[test]
    fn digit_keys_pick_an_option_in_single_select() {
        let (ov, mut rx) = ask_ov(ask_q(&["A", "B", "C"], false, false, None));
        assert!(ov.on_key(key(KeyCode::Char('2')), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["B"])]"#);
    }

    #[test]
    fn other_still_takes_custom_text() {
        let (ov, mut rx) = ask_ov(ask_q(&["A"], false, false, None));
        let ov = press(ov, &[KeyCode::Down, KeyCode::Enter]);
        assert!(press(ov, &typed("hi")).on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Custom("hi")]"#);
    }

    #[test]
    fn picker_footer_names_the_keys() {
        let (lines, _) = ask_select(&ask_q(&["Yes", "No"], false, true, None)).render(60, 20, &km());
        let t: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert_eq!(t.last().map(String::as_str), Some("  y yes · n no · Enter choose · Tab/→ note · Esc cancel"));
    }

    #[test]
    fn every_option_shows_its_preview_and_a_declared_kind_labels_the_box() {
        let mut q = ask_q(&["A", "B"], false, false, None);
        q.options[0].preview = Some("fn a() {}".into());
        q.options[1].preview = Some("plain words".into());
        q.options[1].kind = Some(mu_base::events::PreviewKind::Diff);
        let (lines, _) = ask_select(&q).render(40, 30, &km());
        let t: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert!(t[2].contains("┌─ code ─") && t[3].contains("fn a() {}"), "{t:?}");
        assert!(t[6].contains("┌─ diff ─") && t[7].contains("plain words"), "{t:?}");
    }

    /// Two questions with two options each, for the back keys and the review.
    fn two_q() -> Vec<AskQuestion> {
        vec![ask_q(&["A", "B"], false, false, None), ask_q(&["X", "Y"], false, false, None)]
    }

    fn open(qs: Vec<AskQuestion>) -> (Overlay, oneshot::Receiver<Option<Vec<Answer>>>) {
        let (tx, rx) = oneshot::channel();
        (Overlay::new_ask(qs, tx), rx)
    }

    /// The overlay's rows as text, trailing spaces dropped.
    fn screen(ov: &mut Overlay) -> Vec<String> {
        let (lines, _) = ov.render(100, 30, 0, &km());
        lines.iter().map(|l| crate::text::line::line_text(l).trim_end().to_string()).collect()
    }

    fn panel_row(text: &str) -> String {
        format!("│{text:<98}│")
    }

    #[test]
    fn left_and_shift_tab_go_back_and_restore_the_answer() {
        let (ov, mut rx) = open(two_q());
        let ov = press(ov, &[KeyCode::Down, KeyCode::Enter]);
        let mut ov = press(ov, &[KeyCode::Left]);
        let t = screen(&mut ov);
        assert!(t.iter().any(|l| l == &panel_row("❯ B")), "the earlier answer is preselected: {t:?}");
        assert!(t.iter().any(|l| l.contains("1/2")), "{t:?}");
        let ov = press(ov, &[KeyCode::Enter, KeyCode::Down, KeyCode::Enter]);
        let mut ov = press(ov, &[KeyCode::BackTab]);
        assert!(screen(&mut ov).iter().any(|l| l.contains("2/2")), "Shift-Tab on the review goes back to question two");
        let ov = press(ov, &[KeyCode::Enter]);
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["B"]), Options(["Y"])]"#);
    }

    #[test]
    fn typing_does_not_filter_an_ask_and_left_still_goes_back() {
        let (ov, _rx) = open(two_q());
        let ov = press(ov, &[KeyCode::Enter]);
        let ov = press(ov, &typed("x"));
        let mut ov = press(ov, &[KeyCode::Left]);
        let t = screen(&mut ov);
        assert!(t.iter().any(|l| l.contains("1/2")), "{t:?}");
        assert!(t.iter().any(|l| l.contains("A")) && t.iter().any(|l| l.contains("B")), "nothing was filtered out");
    }

    #[test]
    fn shift_tab_restores_notes_and_custom_text() {
        let (ov, mut rx) = open(two_q());
        let ov = press(ov, &[KeyCode::Right]);
        let ov = press(ov, &typed("why"));
        let ov = press(ov, &[KeyCode::Enter]);
        let mut ov = press(ov, &[KeyCode::BackTab]);
        assert!(
            screen(&mut ov).iter().any(|l| l == &panel_row("    note: why")),
            "the note comes back under its option"
        );
        let ov = press(ov, &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
        let ov = press(ov, &typed("hi"));
        let ov = press(ov, &[KeyCode::Enter]);
        let mut ov = press(ov, &[KeyCode::BackTab]);
        assert!(
            screen(&mut ov).iter().any(|l| l == &panel_row("❯ hi")),
            "the custom answer comes back on the free row"
        );
        let ov = press(ov, &[KeyCode::Enter, KeyCode::Enter]);
        let mut ov = press(ov, &[KeyCode::Enter]);
        assert!(screen(&mut ov).iter().any(|l| l.contains("Review your answers")));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Custom("hi"), Options(["X"])]"#);
    }

    #[test]
    fn review_reopens_a_question_and_returns_to_the_review() {
        let (ov, mut rx) = open(two_q());
        let mut ov = press(ov, &[KeyCode::Enter, KeyCode::Enter]);
        let t = screen(&mut ov);
        assert!(t.iter().any(|l| l.contains("1. Q?") && l.ends_with('A')), "{t:?}");
        assert!(t.iter().any(|l| l.contains("2. Q?") && l.ends_with('X')), "{t:?}");
        assert!(t.iter().any(|l| l == "❯ Submit answers"), "Submit starts highlighted: {t:?}");
        let mut ov = press(ov, &[KeyCode::Up, KeyCode::Enter]);
        let t = screen(&mut ov);
        assert!(t.iter().any(|l| l.contains("2/2")), "{t:?}");
        assert!(t.iter().any(|l| l == &panel_row("❯ X")), "the earlier answer is preselected: {t:?}");
        let mut ov = press(ov, &[KeyCode::Down, KeyCode::Enter]);
        assert!(screen(&mut ov).iter().any(|l| l.contains("2. Q?") && l.ends_with('Y')));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["A"]), Options(["Y"])]"#);
    }

    #[test]
    fn esc_cancels_the_ask_from_the_review_and_from_any_question() {
        let (ov, mut rx) = open(two_q());
        let ov = press(ov, &[KeyCode::Enter, KeyCode::Enter]);
        assert!(ov.on_key(key(KeyCode::Esc), &km()).0.is_none());
        assert_eq!(answer(&mut rx), "[Cancelled, Cancelled]", "Esc on the review cancels everything");
        let (ov, mut rx) = open(two_q());
        let ov = press(ov, &[KeyCode::Enter]);
        assert!(ov.on_key(key(KeyCode::Esc), &km()).0.is_none());
        assert_eq!(answer(&mut rx), "[Options([\"A\"]), Cancelled]", "Esc on question 2 cancels from there");
    }

    #[test]
    fn footers_name_the_back_and_cancel_keys_per_step() {
        let (ov, _rx) = open(two_q());
        let mut ov = ov;
        assert!(screen(&mut ov).last().is_some_and(|l| l.ends_with("Esc cancel")), "{:?}", screen(&mut ov));
        let ov = press(ov, &[KeyCode::Enter]);
        let mut ov = ov;
        assert!(screen(&mut ov).last().is_some_and(|l| l.ends_with("⇧Tab back · Esc cancel")));
        let ov = press(ov, &[KeyCode::Enter]);
        let mut ov = ov;
        assert!(screen(&mut ov).last().is_some_and(|l| l.contains("Enter reopen or submit")));
    }

    #[test]
    fn ask_hints_are_outside_the_panel_in_each_input_mode() {
        let (ov, _rx) = open(vec![ask_q(&["A"], false, false, None)]);
        let mut ov = ov;
        let t = screen(&mut ov);
        assert!(t[t.len() - 2].starts_with('╰'));
        assert!(t.last().unwrap().ends_with("Esc cancel"));

        let mut note = press(ov, &[KeyCode::Right]);
        let t = screen(&mut note);
        assert!(t[t.len() - 2].starts_with('╰'));
        assert_eq!(t.last().unwrap(), "Enter submit · Shift/Alt/Ctrl-Enter newline · Esc to options");

        let ov = press(note, &[KeyCode::Esc, KeyCode::Down, KeyCode::Enter]);
        let mut text = ov;
        let t = screen(&mut text);
        assert!(t[t.len() - 2].starts_with('╰'));
        assert_eq!(t.last().unwrap(), "Enter submit · Shift/Alt/Ctrl-Enter newline · Esc to options");
    }

    #[test]
    fn a_single_question_shows_no_position_and_no_review() {
        let (ov, mut rx) = open(vec![ask_q(&["A", "B"], false, false, None)]);
        let mut ov = ov;
        assert!(!screen(&mut ov).iter().any(|l| l.contains("/1")));
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["A"])]"#);
    }

    #[test]
    fn going_back_restores_a_multi_select_set() {
        let qs = vec![ask_q(&["X", "Y", "Z"], true, false, None), ask_q(&["P", "Q"], false, false, None)];
        let (ov, mut rx) = open(qs);
        let ov = press(ov, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Char(' '), KeyCode::Enter]);
        let mut ov = press(ov, &[KeyCode::BackTab]);
        let t = screen(&mut ov);
        assert!(t.iter().any(|l| l == &panel_row("❯ [x] X")), "{t:?}");
        assert!(t.iter().any(|l| l == &panel_row("  [x] Y")), "{t:?}");
        assert!(t.iter().any(|l| l == &panel_row("  [ ] Z")), "{t:?}");
        let ov = press(ov, &[KeyCode::Enter, KeyCode::Enter]);
        assert!(ov.on_key(key(KeyCode::Enter), &km()).0.is_none());
        assert_eq!(answer(&mut rx), r#"[Options(["X", "Y"]), Options(["P"])]"#);
    }

    #[test]
    fn dependency_plan_confirmation_defaults_to_cancel_and_scrolls_long_facts_at_narrow_width() {
        let detail = [
            "Host: worker.example · MU_HOME ~/.mu",
            "Source: https://example.invalid/releases/tool.tar.gz",
            "Pin: v1.2.3 · destination: ~/.mu/bin/tool",
            "Verification: SHA-256 against the release sums; partial downloads are discarded.",
            "Impacts: writes [gateway] plugin = omp; the gateway restarts; billing routes do not change.",
        ]
        .join("\n");
        let ov = Overlay::Dependencies {
            sel: Select::new(
                "Install omp on worker.example?",
                vec![
                    Item { label: "Cancel".into(), detail: "nothing changes".into() },
                    Item { label: "Install".into(), detail: "run this plan".into() },
                ],
            )
            .preselect(0)
            .context(&detail),
            confirming: true,
        };
        let (rest, event) = ov.on_key(key(KeyCode::Enter), &km());
        assert!(rest.is_none());
        assert!(matches!(event, Some(OverlayEvent::Dependency(Some(0), true))));

        let context = format!("Plan facts · PgUp up / PgDn down\n\n{detail}");
        let mut ov = Overlay::Dependencies {
            sel: Select::new(
                "Install omp on worker.example?",
                vec![Item { label: "Cancel".into(), detail: "nothing changes".into() }],
            )
            .context(&context),
            confirming: true,
        };
        let first = ov.render(32, 10, 0, &km()).0;
        let first_text: Vec<_> = first.iter().map(crate::text::line::line_text).collect();
        assert!(first_text.iter().any(|line| line.contains("Plan facts")), "{first_text:?}");
        assert!(first.iter().all(|line| crate::text::line::line_width(line) <= 32));
        let mut seen = first_text.join(" ");
        for _ in 0..30 {
            ov = ov.on_key(key(KeyCode::PageDown), &km()).0.expect("picker stays open");
            let lines = ov.render(32, 10, 0, &km()).0;
            assert!(lines.iter().all(|line| crate::text::line::line_width(line) <= 32));
            seen.push_str(&lines.iter().map(crate::text::line::line_text).collect::<Vec<_>>().join(" "));
        }
        assert!(seen.contains("Source:"), "{seen}");
        assert!(seen.contains("Verification:"), "{seen}");
        assert!(seen.contains("Impacts:"), "{seen}");
    }
}
