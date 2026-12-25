//! `/roles` (the roles editor) and `/modelset`, as the TUI does them: its host calls, its drafts and its lines. A role is
//! edited as a draft (its model, thinking level and, for a custom role, fallbacks, description and delegation) that is
//! written only by Save.
use super::{
    Act, Ask, Input, Pending, Pick, REFRESH_ROWS_STEP, REFRESH_SOURCE_STEP, REFRESH_SOURCES_STEP, Setup, Typed, login,
    mcp,
};
use crate::ux::Confirmed;
use crate::ux::copy::{self, term};
use crate::ux::secret::Entry;
use crate::views::setup::{Control, FormRow, Group, Panel, Status, Tone, models};
use mu_base::chatgpt::{LABEL, PROVIDER_ID};
use mu_base::model_config::{RoleMeta, valid_set_name};
use mu_base::models::{Thinking, split_level};
use mu_base::roles::{self, RoleView};
use mu_front::flow::Tag;
use mu_front::host::decode;
use mu_front::host::models::{
    EDIT_CUSTOM_ROLE, EDIT_CUSTOM_ROLE_WITH_FAILOVER, EDIT_FAILOVER_THRESHOLD, EDIT_ROLE_WITH_FAILOVER, EditCustomRole,
    EditCustomRoleWithFailover, EditRoleWithFailover, MODEL_ROWS, ModelKind, ModelRows, NEW_SET, REFRESH_SOURCE,
    REFRESH_SOURCES, ROLE_TABLE, RoleTable, SET_TABLE, SWITCH_SET, SetTable, Switched,
};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The roles of the active set, and the role being edited.
pub(super) struct Roles {
    set: String,
    path: PathBuf,
    roles: Vec<RoleView>,
    failover: std::collections::BTreeMap<String, Vec<String>>,
    threshold: String,
    edit: Option<Edit>,
    /// The models that take `persistent`.
    persistent: Vec<String>,
}

impl From<RoleTable> for Roles {
    fn from(t: RoleTable) -> Self {
        Self {
            set: t.set,
            path: t.path,
            roles: t.roles,
            failover: t.failover,
            threshold: t.wait_threshold,
            edit: None,
            persistent: t.persistent,
        }
    }
}

/// A role's draft: what it was, and what Save would write.
struct Edit {
    at: usize,
    /// The role is new and unsaved: it disappears when the edit is left without saving.
    added: bool,
    original: Option<String>,
    draft: Option<String>,
    chain: Vec<String>,
    /// A custom role's `[roles.<name>]` settings.
    meta: Option<RoleMeta>,
    meta_original: Option<RoleMeta>,
}

/// The screen on show, and what its rows mean.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Screen {
    Roles,
    /// The role's form: what each stop does.
    Form(Vec<Stop>),
    /// The models the providers list, by id.
    Models(Target, Vec<String>),
    Failover,
    Alternative(usize, Vec<Change>),
    Thinking,
    /// The roles the edited one may fall back to.
    Fallbacks(Vec<String>),
    /// The sets by name, then New set.
    Sets(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Primary,
    Alternative,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Move(usize),
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Model,
    Thinking,
    Failover,
    Fallbacks,
    Description,
    Delegate,
    Clear,
    Delete,
    Cancel,
    Save,
}

/// What a call of the models panel is for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Call {
    /// The roles table.
    Table,
    Rows(Target),
    Threshold,
    Saved {
        role: String,
        set: String,
        cleared: bool,
    },
    Deleted {
        role: String,
        set: String,
    },
    /// The table after a write: shown with `notice`.
    Reload(String),
    Sets,
    ImportOffers,
    DeleteSet(String),
    RenameSet(String, String),
    Switch(String),
    NewSet(String),
}

fn row(label: &str, detail: &str, check: bool) -> crate::views::setup::Row {
    login::row(label, detail, check)
}

impl Setup {
    /// The session's mode, which a set switch is made for.
    pub fn mode_is(&mut self, mode: Option<String>) {
        self.mode = mode;
    }

    /// `/roles`: the roles of the active set.
    pub(super) fn models_start(&mut self) -> Vec<Act> {
        self.roles = None;
        self.ask(Pending::Models(Call::Table), ROLE_TABLE, Value::Null)
    }

    /// `/modelset`: the sets.
    pub(super) fn sets_start(&mut self) -> Vec<Act> {
        self.ask(Pending::Models(Call::Sets), SET_TABLE, Value::Null)
    }

    pub(super) fn set_delete(&mut self, name: String, _: Confirmed) -> Vec<Act> {
        self.ask(Pending::Models(Call::DeleteSet(name.clone())), mu_front::host::models::DELETE_SET, json!(name))
    }

    pub(super) fn models_reply(&mut self, call: Call, r: Result<Value, String>) -> Vec<Act> {
        match call {
            Call::Table => match decode::<RoleTable>(r) {
                Ok(t) => {
                    self.roles = Some(t.into());
                    if let Some(aim) = self.aim.take() {
                        self.models_text(Input::RoleName, &aim)
                    } else {
                        self.show_roles(None);
                        Vec::new()
                    }
                }
                Err(e) => self.fail(format!("Cannot read the model roles: {e}")),
            },
            Call::Reload(notice) => match decode::<RoleTable>(r) {
                Ok(t) => {
                    self.roles = Some(t.into());
                    self.show_roles(None);
                    vec![Act::Say(notice), Act::RefreshCommands]
                }
                Err(e) => self.fail(format!("Cannot read the model roles: {e}")),
            },
            Call::Rows(target) => match decode::<ModelRows>(r) {
                Ok(rows) => {
                    if self.show_models(target, rows) {
                        self.start_models_refresh()
                    } else {
                        Vec::new()
                    }
                }
                Err(e) => self.fail(format!("Cannot list models: {e}")),
            },
            Call::Threshold => match decode::<()>(r) {
                Ok(()) => self.ask(
                    Pending::Models(Call::Reload("Saved global failover threshold".into())),
                    ROLE_TABLE,
                    Value::Null,
                ),
                Err(e) => {
                    self.show_roles(Some(format!("Could not save the threshold: {e}")));
                    Vec::new()
                }
            },
            Call::Saved { role, set, cleared } => match decode::<()>(r) {
                Ok(()) => {
                    let notice = if cleared {
                        format!("cleared @{role} in set {set}")
                    } else {
                        format!("saved @{role} in set {set}")
                    };
                    self.ask(Pending::Models(Call::Reload(notice)), ROLE_TABLE, Value::Null)
                }
                Err(e) => self.fail(format!("Could not save @{role}: {e}")),
            },
            Call::Deleted { role, set } => match decode::<()>(r) {
                Ok(()) => {
                    let notice = format!("deleted @{role} from set {set}");
                    self.ask(Pending::Models(Call::Reload(notice)), ROLE_TABLE, Value::Null)
                }
                Err(e) => self.fail(format!("Could not delete @{role}: {e}")),
            },
            Call::Sets => match decode::<SetTable>(r) {
                Ok(t) => {
                    self.show_sets(t);
                    Vec::new()
                }
                Err(e) => self.fail(format!("Cannot read the model sets: {e}")),
            },
            Call::ImportOffers => match decode::<Vec<super::ImportOffer>>(r) {
                Ok(offers) if offers.is_empty() => {
                    self.fail("There is nothing to import: no omp or pi setup is found.".into())
                }
                Ok(mut offers) if offers.len() == 1 => {
                    let source = offers.remove(0).source;
                    self.ask(Pending::Import(source.clone()), super::IMPORT_MODELS, json!(source))
                }
                Ok(offers) => {
                    let host = self.host.as_deref().unwrap_or("").to_string();
                    self.show_offer(host, super::Offer::Import(offers));
                    Vec::new()
                }
                Err(e) => self.fail(e),
            },
            Call::DeleteSet(name) => match decode::<()>(r) {
                Ok(()) => vec![Act::Say(format!("model set {name} deleted")), Act::RefreshCommands],
                Err(e) => self.fail(e),
            },
            Call::RenameSet(old, new) => match decode::<()>(r) {
                Ok(()) => vec![Act::Say(format!("model set {old} renamed to {new}")), Act::RefreshCommands],
                Err(e) => self.fail(e),
            },
            Call::Switch(name) => match decode::<Switched>(r) {
                Ok(Switched { mode_model: Some(m), .. }) => vec![Act::SetModel(m)],
                Ok(Switched { default: Some(v), .. }) => {
                    vec![
                        Act::SetModel("@default".into()),
                        Act::Say(format!("Model set {name}: {} = {v}", term::DEFAULT_MODEL)),
                    ]
                }
                Ok(_) => vec![Act::Say(format!(
                    "Model set {name} has no {}; this session keeps its model",
                    term::DEFAULT_MODEL
                ))],
                Err(e) => self.fail(e),
            },
            Call::NewSet(name) => match decode::<Option<String>>(r) {
                Ok(from) => vec![
                    Act::Say(format!(
                        "model set {name} created from {} and active; /roles edits its roles",
                        from.as_deref().unwrap_or("nothing")
                    )),
                    Act::RefreshCommands,
                ],
                Err(e) => self.fail(e),
            },
        }
    }

    // ------------------------------------------------------------------------------------------------- the roles

    fn show_roles(&mut self, error: Option<String>) {
        let Some(r) = &self.roles else { return };
        let mut rows: Vec<_> = r.roles.iter().map(|v| row(&copy::role(&v.name), &v.row(), false)).collect();
        rows.push(row("New role…", "", false));
        rows.push(row("Failover settings…", &format!("Global wait threshold: {}", r.threshold), false));
        let panel = models::roles(&r.set, &r.path.display().to_string(), rows, None);
        self.show(panel, Pick::Models(Screen::Roles));
        self.status = error.map(|line| Status { tone: Tone::Err, line: line.into() });
    }

    /// Opens the role at `at` for editing (a new one when `added`).
    fn open_edit(&mut self, at: usize, added: bool) {
        let Some(r) = &mut self.roles else { return };
        let role = &r.roles[at];
        let meta = role.custom.then(|| role.meta());
        let value = role.value.clone();
        let chain = r.failover.get(&role.name).map_or_else(Vec::new, Clone::clone);
        r.edit =
            Some(Edit { at, added, original: value.clone(), draft: value, chain, meta_original: meta.clone(), meta });
        self.show_edit(0, None);
    }

    /// Leaves the edit without saving; a role begun and never saved disappears.
    fn cancel_edit(&mut self) {
        if let Some(r) = &mut self.roles
            && r.edit.take().is_some_and(|e| e.added)
        {
            r.roles.pop();
        }
        self.show_roles(None);
    }

    /// The role this one runs on when it has no model of its own: the first set role in its chain.
    fn effective_fallback(r: &Roles, role: &RoleView, meta: Option<&RoleMeta>) -> Option<(String, String)> {
        let Some(meta) = meta else { return role.fallback.clone() };
        let set = |name: &str| r.roles.iter().find(|v| v.name == name).and_then(|v| v.value.clone());
        roles::first_set(&roles::custom_chain(&role.name, &meta.fallback), set)
    }

    /// The role's form, with the highlight on `selected`.
    fn show_edit(&mut self, selected: usize, message: Option<&str>) {
        let Some(r) = &self.roles else { return };
        let Some(e) = &r.edit else { return };
        let role = &r.roles[e.at];
        // gate: allow(swallowed-error) no draft yet means no model and no level: the form shows them empty
        let (model, level) = e.draft.as_deref().map(split_level).unwrap_or_default();
        let thinking = level.map_or_else(
            || "No override".to_string(),
            |t| {
                if t == Thinking::Low && e.draft.as_deref().is_some_and(|v| v.ends_with(":minimal")) {
                    "low".into()
                } else {
                    t.as_str().into()
                }
            },
        );
        let effective = Self::effective_fallback(r, role, e.meta.as_ref());
        let fallback =
            effective.as_ref().map_or_else(|| role.unset.clone(), |(r, v)| format!("{} ({v})", copy::role(r)));
        let model_detail = if !model.is_empty() {
            model
        } else if effective.is_some() {
            format!("Not assigned · fallback {fallback}")
        } else {
            format!("Not assigned · {}", role.unset)
        };
        let popup = |label: &str, text: String| FormRow { label: label.into(), control: Control::Popup(text) };
        let value = |label: &str, text: String, chevron| FormRow {
            label: label.into(),
            control: Control::Value { text, chevron },
        };
        let mut stops = vec![Stop::Model, Stop::Thinking, Stop::Failover];
        let alternatives = match e.chain.len() {
            0 => "No alternatives".into(),
            1 => e.chain[0].clone(),
            n => copy::count(n, "alternative", "alternatives"),
        };
        let mut groups = vec![Group {
            title: None,
            rows: vec![
                popup("Model", model_detail),
                popup("Thinking", thinking),
                value("Rate-limit failover", alternatives, true),
            ],
        }];
        if let Some(meta) = &e.meta {
            let chain = if meta.fallback.is_empty() {
                "None · nothing is tried before @task's chain".to_string()
            } else {
                meta.fallback.iter().map(|f| copy::role(f)).collect::<Vec<_>>().join(" then ")
            };
            let description = meta.description.as_deref().and_then(|d| d.lines().next()).unwrap_or("None");
            groups.push(Group {
                title: Some("Custom role"),
                rows: vec![
                    value("Fallbacks", chain, true),
                    value("Description", description.into(), true),
                    FormRow { label: "Delegate".into(), control: Control::Switch(meta.delegate) },
                ],
            });
            stops.extend([Stop::Fallbacks, Stop::Description, Stop::Delegate]);
        }
        let mut last = Vec::new();
        if e.draft.is_some() || e.original.is_some() {
            last.push(value("Clear assignment", format!("Save restores {fallback}"), false));
            stops.push(Stop::Clear);
        }
        if role.custom {
            last.push(value("Delete role…", format!("from set {}", r.set), false));
            stops.push(Stop::Delete);
        }
        if !last.is_empty() {
            groups.push(Group { title: None, rows: last });
        }
        stops.extend([Stop::Cancel, Stop::Save]);
        let status = message.map(|m| Status { tone: Tone::Warn, line: m.into() });
        let panel = models::edit(&copy::role(&role.name), groups, selected, status, None);
        self.show(panel, Pick::Models(Screen::Form(stops)));
    }

    fn show_thinking(&mut self) {
        let Some((r, e)) = self.roles.as_ref().and_then(|r| r.edit.as_ref().map(|e| (r, e))) else { return };
        let Some((model, level)) = e.draft.as_deref().map(split_level) else { return };
        let levels = Thinking::levels(r.persistent.contains(&model));
        let mut rows = vec![row("No override", "Do not force a thinking level", false)];
        rows.extend(levels.iter().map(|n| row(n, "", false)));
        let at = level.and_then(|t| levels.iter().position(|s| *s == t.as_str())).map_or(0, |i| i + 1);
        let name = format!("@{}", r.roles[e.at].name);
        self.show(models::thinking(&name, rows, at, None), Pick::Models(Screen::Thinking));
    }

    /// Every role the edited one may fall back to, with its place in the chain; `keep` stays highlighted.
    fn show_fallbacks(&mut self, keep: Option<&str>) {
        let Some((r, e)) = self.roles.as_ref().and_then(|r| r.edit.as_ref().map(|e| (r, e))) else { return };
        let name = r.roles[e.at].name.clone();
        // gate: allow(swallowed-error) a role without metadata has no fallbacks
        let list = e.meta.as_ref().map(|m| m.fallback.clone()).unwrap_or_default();
        let choices: Vec<String> = r.roles.iter().map(|v| v.name.clone()).filter(|v| *v != name).collect();
        let mut rows: Vec<_> = choices
            .iter()
            .map(|c| {
                let detail = match list.iter().position(|f| f == c) {
                    Some(i) => format!("Fallback {} · Enter removes it", i + 1),
                    None => "Enter adds it at the end".into(),
                };
                row(&copy::role(c), &detail, false)
            })
            .collect();
        rows.push(row("Done", "Back to the role", false));
        let chain = if list.is_empty() {
            "No fallbacks of its own".to_string()
        } else {
            format!("Tried in order: {}", list.iter().map(|f| format!("@{f}")).collect::<Vec<_>>().join(" then "))
        };
        let note = format!("{chain}. Then @task's chain: agents naming @{name} use it when nothing here is set.");
        let at = keep
            .and_then(|k| choices.iter().position(|c| c == k))
            .or_else(|| list.first().and_then(|f| choices.iter().position(|c| c == f)))
            .unwrap_or(0);
        self.show(
            models::fallbacks(&copy::role(&name), &note, rows, at, None),
            Pick::Models(Screen::Fallbacks(choices)),
        );
    }

    fn show_failover(&mut self, selected: usize) {
        let Some(r) = &self.roles else { return };
        let Some(e) = &r.edit else { return };
        let title = format!("Rate-limit failover for @{}", r.roles[e.at].name);
        let mut rows = vec![row("Add model…", "", false)];
        for (i, model) in e.chain.iter().enumerate() {
            rows.push(row(&format!("{} · {model}", i + 1), "Move or remove", false));
        }
        rows.push(row("Done", "Return to role", false));
        let note = if e.draft.is_some() {
            "Tried in order. Save the role to apply changes."
        } else {
            "Until assigned, this role uses its fallback’s failover settings."
        };
        self.show(models::choices(title, rows, selected, note, None), Pick::Models(Screen::Failover));
    }

    fn show_alternative(&mut self, at: usize) {
        let Some(e) = self.roles.as_ref().and_then(|r| r.edit.as_ref()) else { return };
        let Some(model) = e.chain.get(at) else {
            self.show_edit(2, None);
            return;
        };
        let mut actions = Vec::new();
        if at > 0 {
            actions.push((row("Move up", "", false), Change::Move(at - 1)));
        }
        if at + 1 < e.chain.len() {
            actions.push((row("Move down", "", false), Change::Move(at + 1)));
        }
        actions.push((row("Remove", "From this role’s alternatives", false), Change::Remove));
        let (rows, changes) = actions.into_iter().unzip();
        let panel = models::choices(model.clone(), rows, 0, "Rate-limit failover", None);
        self.show(panel, Pick::Models(Screen::Alternative(at, changes)));
    }

    fn start_models_refresh(&mut self) -> Vec<Act> {
        self.models_refresh += 1;
        let tag = Tag::unowned(REFRESH_SOURCES_STEP).noted(&self.models_refresh.to_string());
        vec![self.call(tag, REFRESH_SOURCES, Value::Null)]
    }

    pub(super) fn models_refresh_reply(&mut self, step: u32, note: &str, r: Result<Value, String>) -> Vec<Act> {
        let Some(Pick::Models(Screen::Models(target, _))) = self.pick else { return Vec::new() };
        if note != self.models_refresh.to_string() {
            return Vec::new();
        }
        let token = self.models_refresh.to_string();
        match step {
            REFRESH_SOURCES_STEP => match decode::<Vec<String>>(r) {
                Ok(sources) => sources
                    .into_iter()
                    .map(|source| {
                        self.call(Tag::unowned(REFRESH_SOURCE_STEP).noted(&token), REFRESH_SOURCE, json!(source))
                    })
                    .collect(),
                Err(e) => self.fail(format!("Could not refresh the model list: {e}")),
            },
            REFRESH_SOURCE_STEP => {
                vec![self.call(Tag::unowned(REFRESH_ROWS_STEP).noted(&token), MODEL_ROWS, Value::Null)]
            }
            REFRESH_ROWS_STEP => match decode::<ModelRows>(r) {
                Ok(rows) => {
                    self.show_models(target, rows);
                    Vec::new()
                }
                Err(e) => self.fail(format!("Could not refresh the model list: {e}")),
            },
            _ => Vec::new(),
        }
    }

    fn show_models(&mut self, target: Target, rows: ModelRows) -> bool {
        let Some((r, e)) = self.roles.as_ref().and_then(|r| r.edit.as_ref().map(|e| (r, e))) else { return false };
        let highlighted = match (&self.pick, &self.screen) {
            (Some(Pick::Models(Screen::Models(_, prev))), Some(Panel::List(l))) => prev.get(l.selected).cloned(),
            _ => None,
        };
        let current =
            e.draft.as_deref().map(|v| split_level(v).0).filter(|m| !m.is_empty() && target == Target::Primary);
        let (mut ids, mut shown) = (Vec::new(), Vec::new());
        for m in rows.rows {
            if target == Target::Alternative && e.chain.contains(&m.id) {
                continue;
            }
            let detail = match &m.kind {
                ModelKind::Direct { provider, key } => {
                    key.map_or_else(|| native_label(provider).to_string(), |k| login::state_word(k).to_string())
                }
                ModelKind::Gateway { native: Some(p), .. } => native_label(p).to_string(),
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
            shown.push(row(&m.id, &detail, current.as_deref() == Some(m.id.as_str())));
            ids.push(m.id);
        }
        if let Some(c) = current.as_ref().filter(|c| !ids.contains(c)) {
            shown.push(row(c, "Current configured model", true));
            ids.push(c.clone());
        }
        let at = highlighted
            .as_deref()
            .and_then(|h| ids.iter().position(|m| m == h))
            .or_else(|| current.as_deref().and_then(|c| ids.iter().position(|m| m == c)))
            .unwrap_or(0);
        let note = rows.error.unwrap_or_else(|| {
            if ids.is_empty() && target == Target::Alternative && !e.chain.is_empty() {
                "No more models available.".into()
            } else if ids.is_empty() {
                "No models available; use /login to configure a provider".into()
            } else {
                "Listed by the providers you have keys for.".into()
            }
        });
        let name = format!("@{}", r.roles[e.at].name);
        let title = match target {
            Target::Primary => format!("Model for {name}"),
            Target::Alternative => format!("Add alternative for {name}"),
        };
        self.show(models::choices(title, shown, at, &note, None), Pick::Models(Screen::Models(target, ids)));
        true
    }

    /// A row of the screen on show chosen. `shown` is the panel it was chosen on, which stays under an alert.
    pub(super) fn models_choose(&mut self, screen: Screen, i: usize, shown: Option<Panel>) -> Vec<Act> {
        match screen {
            Screen::Roles => {
                let Some(r) = &self.roles else { return Vec::new() };
                if i < r.roles.len() {
                    self.open_edit(i, false);
                } else if i > r.roles.len() {
                    self.typed = Some(Self::threshold_field(&r.threshold));
                } else {
                    self.typed = Some(Typed {
                        input: Input::RoleName,
                        label: "Role name".into(),
                        value: Entry::blank(false),
                        note: None,
                    });
                }
                Vec::new()
            }
            Screen::Form(stops) => self.form_stop(stops.get(i).copied(), i, shown),
            Screen::Failover if i == 0 => {
                self.ask(Pending::Models(Call::Rows(Target::Alternative)), MODEL_ROWS, Value::Null)
            }
            Screen::Failover => {
                self.show_alternative(i - 1);
                Vec::new()
            }
            Screen::Alternative(at, changes) => {
                let Some(e) = self.roles.as_mut().and_then(|r| r.edit.as_mut()) else { return Vec::new() };
                let selected = match changes[i] {
                    Change::Move(to) => {
                        e.chain.swap(at, to);
                        to + 1
                    }
                    Change::Remove => {
                        e.chain.remove(at);
                        at.min(e.chain.len()) + 1
                    }
                };
                self.show_failover(selected);
                Vec::new()
            }
            Screen::Models(Target::Alternative, ids) => {
                if let (Some(id), Some(e)) = (ids.get(i), self.roles.as_mut().and_then(|r| r.edit.as_mut())) {
                    e.chain.push(id.clone());
                }
                self.show_failover(0);
                Vec::new()
            }
            Screen::Models(Target::Primary, ids) => {
                if let (Some(id), Some(e)) = (ids.get(i), self.roles.as_mut().and_then(|r| r.edit.as_mut())) {
                    let suffix = e
                        .draft
                        .as_deref()
                        .map(|v| v[split_level(v).0.len()..].to_string())
                        // gate: allow(swallowed-error) no draft has no level suffix to keep
                        .unwrap_or_default();
                    e.draft = Some(format!("{id}{suffix}"));
                }
                self.show_edit(0, None);
                Vec::new()
            }
            Screen::Thinking => {
                if let Some(e) = self.roles.as_mut().and_then(|r| r.edit.as_mut())
                    && let Some(value) = &e.draft
                {
                    let (model, _) = split_level(value);
                    e.draft = Some(match i.checked_sub(1) {
                        None => model,
                        Some(n) => format!("{model}:{}", Thinking::NAMES.get(n).copied().unwrap_or("off")),
                    });
                }
                self.show_edit(1, None);
                Vec::new()
            }
            Screen::Fallbacks(choices) => {
                let Some(choice) = choices.get(i).cloned() else {
                    self.show_edit(3, None);
                    return Vec::new();
                };
                if let Some(meta) = self.roles.as_mut().and_then(|r| r.edit.as_mut()).and_then(|e| e.meta.as_mut()) {
                    match meta.fallback.iter().position(|f| *f == choice) {
                        Some(at) => {
                            meta.fallback.remove(at);
                        }
                        None => meta.fallback.push(choice.clone()),
                    }
                }
                self.show_fallbacks(Some(&choice));
                Vec::new()
            }
            Screen::Sets(names) => match names.get(i).cloned() {
                Some(name) => {
                    let args = json!((&name, &self.mode));
                    self.ask(Pending::Models(Call::Switch(name)), SWITCH_SET, args)
                }
                None => {
                    self.typed = Some(Typed {
                        input: Input::SetName,
                        label: "Set name".into(),
                        value: Entry::blank(false),
                        note: None,
                    });
                    Vec::new()
                }
            },
        }
    }

    fn form_stop(&mut self, stop: Option<Stop>, at: usize, shown: Option<Panel>) -> Vec<Act> {
        let Some(stop) = stop else { return Vec::new() };
        match stop {
            Stop::Model => self.ask(Pending::Models(Call::Rows(Target::Primary)), MODEL_ROWS, Value::Null),
            Stop::Failover => {
                self.show_failover(0);
                Vec::new()
            }
            Stop::Thinking => {
                if self.roles.as_ref().and_then(|r| r.edit.as_ref()).is_some_and(|e| e.draft.is_some()) {
                    self.show_thinking();
                } else {
                    self.show_edit(at, Some("Choose a model first"));
                }
                Vec::new()
            }
            Stop::Fallbacks => {
                self.show_fallbacks(None);
                Vec::new()
            }
            Stop::Description => {
                let current = self
                    .roles
                    .as_ref()
                    .and_then(|r| r.edit.as_ref())
                    .and_then(|e| e.meta.as_ref())
                    .and_then(|m| m.description.clone())
                    // gate: allow(swallowed-error) a role with no description starts the field empty
                    .unwrap_or_default();
                self.typed = Some(Typed {
                    input: Input::RoleDescription,
                    label: "Description".into(),
                    value: Entry::plain(&current),
                    note: None,
                });
                Vec::new()
            }
            Stop::Delegate => {
                if let Some(meta) = self.roles.as_mut().and_then(|r| r.edit.as_mut()).and_then(|e| e.meta.as_mut()) {
                    meta.delegate = !meta.delegate;
                }
                self.show_edit(at, None);
                Vec::new()
            }
            Stop::Clear => {
                if let Some(e) = self.roles.as_mut().and_then(|r| r.edit.as_mut()) {
                    e.draft = None;
                }
                self.show_edit(at, None);
                Vec::new()
            }
            Stop::Delete => {
                let Some(r) = &self.roles else { return Vec::new() };
                let Some(e) = &r.edit else { return Vec::new() };
                let role = &r.roles[e.at];
                let mut detail = format!("Removes it from set {} and its [roles.{}] settings.", r.set, role.name);
                if !role.other_sets.is_empty() {
                    detail.push_str(&format!(" It stays set in {}.", role.other_sets.join(", ")));
                }
                if !role.agents.is_empty() {
                    detail.push_str(&format!(" Agents naming it: {}.", role.agents.join(", ")));
                }
                detail.push_str(" This cannot be undone: models.toml is written at once.");
                let title = format!("Delete @{}?", role.name);
                self.asking = Some(Ask::DeleteRole(role.name.clone()));
                self.screen = shown;
                vec![Act::Confirm { title, detail, ok: "Delete" }]
            }
            Stop::Cancel => {
                self.cancel_edit();
                Vec::new()
            }
            Stop::Save => self.save_edit(),
        }
    }

    fn save_edit(&mut self) -> Vec<Act> {
        let Some(r) = &self.roles else { return Vec::new() };
        let Some(e) = &r.edit else { return Vec::new() };
        let name = &r.roles[e.at].name;
        let original = r.failover.get(name).map_or(&[][..], Vec::as_slice);
        if e.draft == e.original && e.meta == e.meta_original && e.chain == original {
            self.cancel_edit();
            return Vec::new();
        }
        let (set, role, chain) = (r.set.clone(), name.clone(), e.chain.clone());
        let (model, cleared) = (e.draft.clone(), e.original.is_some() && e.draft.is_none());
        let call = Pending::Models(Call::Saved { role: role.clone(), set: set.clone(), cleared });
        match e.meta.clone() {
            Some(meta) => {
                let args = serde_json::to_value(EditCustomRoleWithFailover { set, role, model, meta, chain })
                    .unwrap_or(Value::Null);
                // gate: allow(destructive-without-confirmed) the form's own Save of what the user just edited; deleting a role asks
                self.ask(call, EDIT_CUSTOM_ROLE_WITH_FAILOVER, args)
            }
            None => {
                let args =
                    serde_json::to_value(EditRoleWithFailover { set, role, model, chain }).unwrap_or(Value::Null);
                self.ask(call, EDIT_ROLE_WITH_FAILOVER, args)
            }
        }
    }

    /// The alert's answer for a role's deletion.
    pub(super) fn role_delete(&mut self, name: String, _: Confirmed) -> Vec<Act> {
        let Some(r) = &self.roles else { return Vec::new() };
        let set = r.set.clone();
        let args = EditCustomRole { set: set.clone(), role: name.clone(), model: None, meta: RoleMeta::default() };
        let args = serde_json::to_value(args).unwrap_or(Value::Null);
        self.screen = None;
        self.ask(Pending::Models(Call::Deleted { role: name, set }), EDIT_CUSTOM_ROLE, args)
    }

    /// Esc on the screen on show: one step back.
    pub(super) fn models_back(&mut self, screen: Screen) -> Vec<Act> {
        match screen {
            Screen::Roles | Screen::Sets(_) => {
                self.roles = None;
                self.screen = None;
            }
            Screen::Form(_) => self.cancel_edit(),
            Screen::Models(Target::Primary, _) | Screen::Thinking | Screen::Fallbacks(_) => self.show_edit(0, None),
            Screen::Models(Target::Alternative, _) => self.show_failover(0),
            Screen::Alternative(at, _) => self.show_failover(at + 1),
            Screen::Failover => self.show_edit(2, None),
        }
        Vec::new()
    }

    fn threshold_field(value: &str) -> Typed {
        Typed {
            input: Input::FailoverThreshold,
            label: "Wait threshold for all roles and sets (e.g. 30s or 2m)".into(),
            value: Entry::plain(value),
            note: None,
        }
    }

    pub(super) fn models_text(&mut self, input: Input, text: &str) -> Vec<Act> {
        match input {
            Input::RoleName => {
                let name = text.trim().trim_start_matches('@').to_string();
                if !valid_set_name(&name) {
                    self.show_roles(Some("role names are a letter, then letters, digits, - or _".into()));
                    return Vec::new();
                }
                let Some(r) = &mut self.roles else { return Vec::new() };
                match r.roles.iter().position(|v| v.name == name) {
                    Some(at) => self.open_edit(at, false),
                    None => {
                        r.roles.push(roles::unsaved(&name));
                        let at = r.roles.len() - 1;
                        self.open_edit(at, true);
                    }
                }
                Vec::new()
            }
            Input::RoleDescription => {
                if let Some(meta) = self.roles.as_mut().and_then(|r| r.edit.as_mut()).and_then(|e| e.meta.as_mut()) {
                    let text = text.trim().to_string();
                    meta.description = (!text.is_empty()).then_some(text);
                }
                self.show_edit(4, None);
                Vec::new()
            }
            Input::FailoverThreshold => {
                let text = text.trim();
                if mu_base::config::parse_duration(text).is_none() {
                    self.typed = Some(Self::threshold_field(text));
                    return self.fail("Enter a duration such as 30s or 2m".into());
                }
                self.ask(Pending::Models(Call::Threshold), EDIT_FAILOVER_THRESHOLD, json!(text))
            }
            Input::SetName => {
                let name = text.trim().to_string();
                self.ask(Pending::Models(Call::NewSet(name.clone())), NEW_SET, json!(name))
            }
            _ => Vec::new(),
        }
    }

    /// Esc in one of those fields: back to the screen it was opened from.
    pub(super) fn models_text_cancel(&mut self, input: Input) -> Vec<Act> {
        match input {
            Input::RoleName | Input::FailoverThreshold => self.show_roles(None),
            Input::RoleDescription => self.show_edit(4, None),
            _ => return self.sets_start(),
        }
        Vec::new()
    }

    fn show_sets(&mut self, t: SetTable) {
        let mut rows: Vec<_> = t
            .sets
            .iter()
            .map(|s| {
                let mut detail = format!("Default: {}", s.default.as_deref().unwrap_or("(none)"));
                if s.active {
                    detail.push_str(" · active");
                }
                row(&s.name, &detail, s.active)
            })
            .collect();
        rows.push(row("New set…", "", false));
        let names = t.sets.into_iter().map(|s| s.name).collect();
        self.show(models::sets(rows, None), Pick::Models(Screen::Sets(names)));
    }

    /// The field a models input shows.
    pub(super) fn models_field(&self, input: Input, label: &str, value: &Entry) -> Panel {
        let title = match input {
            Input::FailoverThreshold => {
                let mut panel = mcp::text("Failover settings", label, value, "30s", None);
                if let Panel::Field(f) = &mut panel {
                    f.buttons.primary = Some("Save");
                }
                return panel;
            }
            Input::RoleName => "New role".to_string(),
            Input::RoleDescription => self
                .roles
                .as_ref()
                .and_then(|r| r.edit.as_ref().map(|e| format!("Describe @{}", r.roles[e.at].name)))
                // gate: allow(swallowed-error) with no role being edited the title is blank
                .unwrap_or_default(),
            _ => "New model set".to_string(),
        };
        mcp::text(&title, label, value, "", None)
    }
}

/// The picker's marker for a model that runs natively: the ChatGPT plan, or the API key.
fn native_label(provider: &str) -> &'static str {
    if provider == PROVIDER_ID { LABEL } else { "key" }
}
