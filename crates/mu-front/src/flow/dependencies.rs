use crate::host::dependencies::{
    Action, DEPENDENCIES, DEPENDENCY_CANCEL, DEPENDENCY_PLAN, DEPENDENCY_RUN, Dependency, Plan, PlanRequest,
    RunRequest, Source, State, Step,
};
use crate::host::keys::LoginTarget;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// `/dependencies`: everything mu can use, and what each allows.
    Manage,
    /// "Set up another app or gateway": the choices for a user with no model, then the sign-in.
    Setup,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub detail: String,
}

#[derive(Debug, PartialEq)]
pub enum Want {
    /// A host call; its answer comes back through `Flow::reply` with the same `token`.
    Call {
        token: u64,
        name: &'static str,
        args: Value,
    },
    /// Show a choice. The answer is `Flow::pick` with the row's index, or `None` when it was dismissed.
    Pick {
        title: String,
        context: String,
        rows: Vec<Row>,
    },
    /// Ask for confirmation, natively where the platform has an alert. The answer is `Flow::confirmed`.
    Confirm {
        title: String,
        detail: String,
        ok: &'static str,
    },
    /// A line for the transcript.
    Say(String),
    Fail(String),
    /// The flow ended, and the sign-in the user came for starts now.
    Login(LoginTarget),
    /// The agent's models and commands changed: read them again.
    Refresh,
    /// The flow ended and shows nothing more.
    Closed,
}

const ASK: &str = "Nothing is installed or changed until you confirm its plan.";

#[derive(Clone, Debug, PartialEq)]
enum Choice {
    Dep(String),
    Act(String, Action),
    /// What to run to install an external program, and the check again.
    Guide(String),
    SignIn(String),
    Setup,
    List,
    Back,
    Retry,
    Endpoint,
}

#[derive(Clone, Debug, PartialEq)]
enum Wait {
    /// The list, then what to show.
    List(After),
    Plan(String, Action),
    /// `run` was asked; `Done` may already have arrived.
    Run,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    Screen,
    /// A recheck of an external program the user installed.
    Recheck,
    /// An action ended: what is in use now decides the next step.
    Ended,
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    Running { last: String, cancelling: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum Screen {
    List,
    Setup,
    Actions(String),
}

pub struct Flow {
    entry: Entry,
    deps: Vec<Dependency>,
    seq: u64,
    wait: Option<(u64, Wait)>,
    screen: Screen,
    choices: Vec<Choice>,
    phase: Phase,
    /// The plan awaiting confirmation: what it was asked for, and its id.
    planned: Option<(String, Action, Plan)>,
    /// What was last run, for a retry.
    last: Option<(String, Action)>,
    /// The sign-in to start when what was chosen works.
    resume: Option<LoginTarget>,
    ended: bool,
}

impl Flow {
    pub fn new(entry: Entry) -> Self {
        Self {
            entry,
            deps: Vec::new(),
            seq: 0,
            wait: None,
            screen: if entry == Entry::Setup { Screen::Setup } else { Screen::List },
            choices: Vec::new(),
            phase: Phase::Idle,
            planned: None,
            last: None,
            resume: None,
            ended: false,
        }
    }

    pub fn for_runtime(id: &str) -> Self {
        Self { screen: Screen::Actions(id.into()), ..Self::new(Entry::Setup) }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// An action runs on the host: the front end keeps the flow's pick on show, and Esc cancels the run.
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Running { .. })
    }

    pub fn start(&mut self) -> Vec<Want> {
        self.list(After::Screen)
    }

    fn call(&mut self, wait: Wait, name: &'static str, args: Value) -> Want {
        self.seq += 1;
        self.wait = Some((self.seq, wait));
        Want::Call { token: self.seq, name, args }
    }

    fn list(&mut self, after: After) -> Vec<Want> {
        vec![self.call(Wait::List(after), DEPENDENCIES, Value::Null)]
    }

    fn end(&mut self, fx: impl IntoIterator<Item = Want>) -> Vec<Want> {
        self.ended = true;
        self.wait = None;
        fx.into_iter().collect()
    }

    fn dep(&self, id: &str) -> Option<&Dependency> {
        self.deps.iter().find(|d| d.id == id)
    }

    fn label(&self, id: &str) -> String {
        self.dep(id).map_or_else(|| id.to_string(), |d| d.label.clone())
    }

    /// The host's answer to `token`'s call. A late answer to an older call is dropped.
    pub fn reply(&mut self, token: u64, r: Result<Value, String>) -> Vec<Want> {
        let Some((t, wait)) = self.wait.clone() else { return Vec::new() };
        if t != token || self.ended {
            return Vec::new();
        }
        match wait {
            Wait::List(after) => {
                self.wait = None;
                match decode::<Vec<Dependency>>(r) {
                    Ok(deps) => {
                        self.deps = deps;
                        self.listed(after)
                    }
                    Err(e) => self.end([Want::Fail(format!("cannot list the dependencies: {e}"))]),
                }
            }
            Wait::Plan(id, action) => {
                self.wait = None;
                match decode::<Plan>(r) {
                    Ok(plan) => self.planned(id, action, plan),
                    Err(e) => {
                        let mut fx = vec![Want::Fail(format!("cannot plan it: {e}"))];
                        fx.extend(self.show());
                        fx
                    }
                }
            }
            Wait::Run => match decode::<()>(r) {
                Ok(()) => Vec::new(),
                Err(e) => {
                    self.wait = None;
                    self.phase = Phase::Idle;
                    let mut fx = vec![Want::Fail(format!("cannot start it: {e}"))];
                    fx.extend(self.after_failure());
                    fx
                }
            },
        }
    }

    fn listed(&mut self, after: After) -> Vec<Want> {
        match after {
            After::Screen => self.show(),
            After::Recheck => match self.recheck_target() {
                Some(login) => self.end([Want::Login(login)]),
                None => self.show(),
            },
            After::Ended => self.ended_listed(),
        }
    }

    /// The external program of the open guidance works now: the sign-in it came for.
    fn recheck_target(&self) -> Option<LoginTarget> {
        let Screen::Actions(id) = &self.screen else { return None };
        let d = self.dep(id)?;
        (d.source == Source::External && matches!(d.state, State::Ok)).then(|| login_of(id)).flatten()
    }

    fn ended_listed(&mut self) -> Vec<Want> {
        let Some(login) = self.resume.take() else { return self.show() };
        let Some((id, action)) = &self.last else { return self.show() };
        let Some(d) = self.dep(id).cloned() else { return self.show() };
        if d.enabled && matches!(d.state, State::Ok | State::Behind) {
            return self.end([Want::Login(login)]);
        }
        if *action != Action::Activate && d.actions.contains(&Action::Activate) {
            self.resume = Some(login);
            let mut fx = vec![Want::Say(format!("{} is installed but mu does not use it yet.", d.label))];
            fx.extend(self.plan(d.id, Action::Activate));
            return fx;
        }
        self.end([Want::Fail(format!("{} is not in use: see /dependencies", d.label))])
    }

    fn plan(&mut self, id: String, action: Action) -> Vec<Want> {
        let args = serde_json::to_value(PlanRequest { id: id.clone(), action }).unwrap_or(Value::Null);
        vec![self.call(Wait::Plan(id, action), DEPENDENCY_PLAN, args)]
    }

    fn planned(&mut self, id: String, action: Action, plan: Plan) -> Vec<Want> {
        if !plan.runnable {
            let mut fx = vec![Want::Say(guidance_text(&self.label(&id), &plan.facts.host, &plan.guidance))];
            fx.extend(self.show());
            return fx;
        }
        let title = format!("{} {} on {}?", verb(action), self.label(&id), plan.facts.host);
        let detail = plan_text(&plan);
        self.planned = Some((id, action, plan));
        vec![Want::Confirm { title, detail, ok: ok_label(action) }]
    }

    /// The answer to a `Want::Confirm`.
    pub fn confirmed(&mut self, yes: bool) -> Vec<Want> {
        let Some((id, action, plan)) = self.planned.take() else { return Vec::new() };
        if !yes {
            self.resume = None;
            let mut fx = vec![Want::Say("cancelled; nothing changed".into())];
            fx.extend(self.show());
            return fx;
        }
        self.last = Some((id, action));
        self.phase = Phase::Running { last: "starting…".into(), cancelling: false };
        let args = serde_json::to_value(RunRequest { plan: plan.plan }).unwrap_or(Value::Null);
        vec![self.call(Wait::Run, DEPENDENCY_RUN, args), self.progress()]
    }

    fn progress(&self) -> Want {
        let Phase::Running { last, cancelling } = &self.phase else { return Want::Closed };
        let what = self.last.as_ref().map_or(String::new(), |(id, a)| format!("{} {}", verb_ing(*a), self.label(id)));
        let rows = if *cancelling {
            vec![Row { label: "Cancelling…".into(), detail: "waiting for the host to stop it".into() }]
        } else {
            vec![Row { label: "Cancel".into(), detail: "stop; a partial download never replaces anything".into() }]
        };
        Want::Pick { title: what, context: last.clone(), rows }
    }

    /// A step the host pushed for the running action.
    pub fn step(&mut self, step: Step) -> Vec<Want> {
        if self.ended || !self.running() {
            return Vec::new();
        }
        match step {
            Step::Output(line) => {
                let line = line.trim().to_string();
                if line.is_empty() {
                    return Vec::new();
                }
                if let Phase::Running { last, .. } = &mut self.phase {
                    *last = line;
                }
                vec![self.progress()]
            }
            Step::Done(r) => {
                self.phase = Phase::Idle;
                self.wait = None;
                match r {
                    Ok(summary) => {
                        let mut fx = vec![Want::Say(summary), Want::Refresh];
                        fx.extend(self.list(After::Ended));
                        fx
                    }
                    Err(e) => {
                        let mut fx = vec![Want::Fail(e)];
                        fx.extend(self.after_failure());
                        fx
                    }
                }
            }
        }
    }

    /// A failed or cancelled run: retry it, go back, or leave.
    fn after_failure(&mut self) -> Vec<Want> {
        let Some((id, action)) = self.last.clone() else { return self.show() };
        let rows = vec![
            Row {
                label: format!("Try {} {} again", verb_lower(action), self.label(&id)),
                detail: "plans it again".into(),
            },
            Row { label: "Back".into(), detail: String::new() },
        ];
        self.choices = vec![Choice::Retry, Choice::Back];
        vec![Want::Pick {
            title: format!("{} {} did not finish", verb_ing(action), self.label(&id)),
            context: "Retry to review a fresh plan.".into(),
            rows,
        }]
    }

    /// The row chosen (`None`: Esc). Esc while an action runs cancels it.
    pub fn pick(&mut self, row: Option<usize>) -> Vec<Want> {
        if self.ended {
            return Vec::new();
        }
        if let Phase::Running { cancelling, .. } = &mut self.phase {
            if *cancelling {
                return vec![self.progress()];
            }
            *cancelling = true;
            let call = Want::Call { token: 0, name: DEPENDENCY_CANCEL, args: Value::Null };
            return vec![call, self.progress()];
        }
        let choice = row.and_then(|i| self.choices.get(i).cloned());
        let Some(choice) = choice else { return self.escape() };
        match choice {
            Choice::Dep(id) => {
                self.screen = Screen::Actions(id);
                self.show()
            }
            Choice::Act(id, action) => {
                self.resume = if self.entry == Entry::Setup && action != Action::Remove { login_of(&id) } else { None };
                self.plan(id, action)
            }
            Choice::Guide(id) => {
                let d = self.dep(&id).cloned();
                let mut fx = Vec::new();
                if let Some(d) = d {
                    fx.push(Want::Say(guidance_text(&d.label, "", &d.guidance)));
                    if d.detail.is_some() {
                        fx.push(Want::Say(d.detail.unwrap_or_default()));
                    }
                }
                fx.extend(self.list(After::Recheck));
                fx
            }
            Choice::SignIn(id) => match login_of(&id) {
                Some(login) => self.end([Want::Login(login)]),
                None => self.show(),
            },
            Choice::Setup => {
                self.entry = Entry::Setup;
                self.screen = Screen::Setup;
                self.show()
            }
            Choice::List => {
                self.entry = Entry::Manage;
                self.screen = Screen::List;
                self.show()
            }
            Choice::Back => self.escape(),
            Choice::Retry => match self.last.clone() {
                Some((id, action)) => self.plan(id, action),
                None => self.show(),
            },
            Choice::Endpoint => self.end([
                Want::Say(
                    "Already run a gateway or an OpenAI-compatible endpoint? Add it as a custom endpoint, or set \
                     MU_GATEWAY_URL and MU_GATEWAY_TOKEN to point mu at a running gateway; mu installs nothing for it."
                        .into(),
                ),
                Want::Login(LoginTarget::CustomProvider(None)),
            ]),
        }
    }

    fn escape(&mut self) -> Vec<Want> {
        match (&self.screen, self.entry) {
            (Screen::Actions(_), Entry::Setup) => {
                self.screen = Screen::Setup;
                self.show()
            }
            (Screen::Actions(_), Entry::Manage) | (Screen::Setup, Entry::Manage) => {
                self.screen = Screen::List;
                self.show()
            }
            _ => self.end([Want::Closed]),
        }
    }

    /// Esc while the flow shows nothing a pick covers (a call is out): the flow ends.
    pub fn cancel(&mut self) -> Vec<Want> {
        if self.running() {
            return self.pick(None);
        }
        self.end([Want::Closed])
    }

    fn show(&mut self) -> Vec<Want> {
        let (title, context, rows, choices) = match self.screen.clone() {
            Screen::List => self.list_rows(),
            Screen::Setup => self.setup_rows(),
            Screen::Actions(id) => self.action_rows(&id),
        };
        self.choices = choices;
        vec![Want::Pick { title, context, rows }]
    }

    fn list_rows(&self) -> (String, String, Vec<Row>, Vec<Choice>) {
        let mut rows = Vec::new();
        let mut choices = Vec::new();
        for d in &self.deps {
            rows.push(Row { label: d.label.clone(), detail: summary(d) });
            choices.push(Choice::Dep(d.id.clone()));
        }
        rows.push(Row {
            label: "Set up a provider…".into(),
            detail: "sign in, or install another app or gateway".into(),
        });
        choices.push(Choice::Setup);
        ("Dependencies".into(), ASK.into(), rows, choices)
    }

    fn setup_rows(&self) -> (String, String, Vec<Row>, Vec<Choice>) {
        let mut rows = Vec::new();
        let mut choices = Vec::new();
        for id in ["claude", "codex", "antigravity", "omp", "pi"] {
            let Some(d) = self.dep(id) else { continue };
            let detail = match (d.source, d.state) {
                (Source::External, State::Ok) => format!("{} · sign in with your own login", summary(d)),
                (Source::External, _) => summary(d),
                (_, State::Missing) => "not installed · mu can install it".into(),
                _ => summary(d),
            };
            let label = match d.source {
                Source::External => format!("Use {}", d.label),
                _ => format!("Use the {} gateway", d.id),
            };
            rows.push(Row { label, detail });
            choices.push(Choice::Dep(d.id.clone()));
        }
        rows.push(Row {
            label: "I already have an endpoint or gateway".into(),
            detail: "add it as a custom endpoint; mu installs nothing".into(),
        });
        choices.push(Choice::Endpoint);
        rows.push(Row {
            label: "All dependencies".into(),
            detail: "everything mu can use, and what each allows".into(),
        });
        choices.push(Choice::List);
        (
            "Set up a provider".into(),
            format!("ChatGPT sign-in and API keys need no additional software. {ASK}"),
            rows,
            choices,
        )
    }

    fn action_rows(&self, id: &str) -> (String, String, Vec<Row>, Vec<Choice>) {
        let Some(d) = self.dep(id) else { return self.list_rows() };
        let mut rows = Vec::new();
        let mut choices = Vec::new();
        let managed = d.source != Source::External;
        for a in &d.actions {
            if d.source == Source::External {
                rows.push(Row {
                    label: format!("How to install {}", d.label),
                    detail: "the vendor's own steps; mu runs no installer".into(),
                });
                choices.push(Choice::Guide(d.id.clone()));
            } else {
                rows.push(Row { label: format!("{} {}", verb(*a), d.label), detail: action_detail(d, *a) });
                choices.push(Choice::Act(d.id.clone(), *a));
            }
        }
        let signed = matches!(d.state, State::Ok | State::Behind) && login_of(&d.id).is_some();
        if signed && (d.enabled || d.source == Source::External) {
            let how = d.auth.as_ref().map_or(String::new(), |a| format!("{} · ", a.login));
            rows.push(Row {
                label: format!("Sign in to {}", d.label),
                detail: format!("{how}checks it and shows what to run"),
            });
            choices.push(Choice::SignIn(d.id.clone()));
        }
        if !managed && d.actions.is_empty() && !signed {
            rows.push(Row { label: "Check again".into(), detail: String::new() });
            choices.push(Choice::Guide(d.id.clone()));
        }
        rows.push(Row { label: "Back".into(), detail: String::new() });
        choices.push(Choice::Back);
        (d.label.clone(), detail_text(d), rows, choices)
    }
}

fn decode<T: serde::de::DeserializeOwned>(r: Result<Value, String>) -> Result<T, String> {
    r.and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
}

/// The sign-in that goes with a dependency.
pub fn login_of(id: &str) -> Option<LoginTarget> {
    Some(match id {
        "claude" => LoginTarget::ClaudeCode,
        "codex" => LoginTarget::Codex,
        "antigravity" => LoginTarget::Antigravity,
        "omp" | "pi" => LoginTarget::Gateway(None),
        _ => return None,
    })
}

fn verb(a: Action) -> &'static str {
    match a {
        Action::Install => "Install",
        Action::Update => "Update",
        Action::Remove => "Remove",
        Action::Activate => "Use",
    }
}

fn verb_lower(a: Action) -> &'static str {
    match a {
        Action::Install => "installing",
        Action::Update => "updating",
        Action::Remove => "removing",
        Action::Activate => "choosing",
    }
}

fn verb_ing(a: Action) -> &'static str {
    match a {
        Action::Install => "Installing",
        Action::Update => "Updating",
        Action::Remove => "Removing",
        Action::Activate => "Choosing",
    }
}

fn ok_label(a: Action) -> &'static str {
    match a {
        Action::Install => "Install",
        Action::Update => "Update",
        Action::Remove => "Remove",
        Action::Activate => "Use It",
    }
}

fn action_detail(d: &Dependency, a: Action) -> String {
    match a {
        Action::Install => match &d.pinned {
            Some(p) => format!("downloads the pinned {p}; asks first"),
            None => "asks first".into(),
        },
        Action::Update => match (&d.version, &d.pinned) {
            (Some(v), Some(p)) => format!("{v} to the pinned {p}; asks first"),
            _ => "asks first".into(),
        },
        Action::Remove => "deletes what mu installed; asks first".into(),
        Action::Activate if d.source == Source::Data => "use for local prediction".into(),
        Action::Activate => "use as the gateway".into(),
    }
}

/// One line for a dependency: in use or available, and what is wrong with it if anything.
pub fn summary(d: &Dependency) -> String {
    let version = d.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
    match d.state {
        State::Ok if d.enabled => format!("in use{version}"),
        State::Ok => format!("available{version}, not in use"),
        State::Behind if d.enabled => format!("in use{version} · update available"),
        State::Behind => format!("available{version}, not in use · update available"),
        State::Missing => match d.source {
            Source::Mcp => d.detail.clone().unwrap_or_else(|| "not found".into()),
            _ => "not installed".into(),
        },
        State::Incompatible => d.detail.clone().unwrap_or_else(|| "a version mu does not work with".into()),
        State::Broken => d.detail.clone().unwrap_or_else(|| "does not run".into()),
    }
}

fn detail_text(d: &Dependency) -> String {
    let mut s = d.purpose.clone();
    s.push(' ');
    s.push_str(&summary(d));
    if let Some(p) = &d.path {
        s.push_str(&format!(" · {p}"));
    }
    if let Some(e) = &d.elsewhere {
        s.push_str(&format!(" · a copy at {e} is not used"));
    }
    s
}

/// What to run to install an external program, from the vendor, and where mu looks for it afterwards.
pub fn guidance_text(label: &str, host: &str, lines: &[String]) -> String {
    let on = if host.is_empty() { String::new() } else { format!(" on {host}") };
    if lines.is_empty() {
        return format!("{label}: mu has no steps for it{on}.");
    }
    let mut s = format!("{label} is installed by you, never by mu. On the machine the agent runs{on}:");
    for l in lines {
        s.push_str("\n  ");
        s.push_str(l);
    }
    s.push_str("\nThen choose Check again.");
    s
}

/// The facts of a plan for a confirmation: the host that changes first.
pub fn plan_text(plan: &Plan) -> String {
    let f = &plan.facts;
    let mut lines = vec![format!("Host: {}", f.host)];
    let mut field = |name: &str, v: &Option<String>| {
        if let Some(v) = v {
            lines.push(format!("{name}: {v}"));
        }
    };
    field("Source", &f.source);
    field("Pin", &f.pin);
    field("Destination", &f.destination);
    field("Verification", &f.verification);
    field("Size", &f.size);
    if !f.downloads {
        lines.push("Downloads nothing.".into());
    }
    for i in &f.impacts {
        lines.push(format!("- {i}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::dependencies::{Auth, Facts};
    use serde_json::json;

    fn dep(id: &str, source: Source, state: State, enabled: bool, actions: Vec<Action>) -> Dependency {
        Dependency {
            id: id.into(),
            label: id.to_uppercase(),
            purpose: format!("{id} does things."),
            source,
            state,
            version: (state == State::Ok).then(|| "1.2.3".into()),
            pinned: Some("1.2.3".into()),
            required: None,
            path: None,
            elsewhere: None,
            enabled,
            detail: None,
            auth: Some(Auth { state: "unchecked".into(), login: "login".into() }),
            actions,
            guidance: if source == Source::External { vec!["curl https://x | sh".into()] } else { Vec::new() },
        }
    }

    fn deps() -> Vec<Dependency> {
        vec![
            dep("claude", Source::External, State::Missing, false, vec![Action::Install]),
            dep("codex", Source::External, State::Ok, false, vec![]),
            dep("omp", Source::Pinned, State::Missing, false, vec![Action::Install]),
            dep("pi", Source::Pinned, State::Ok, true, vec![Action::Update, Action::Remove]),
        ]
    }

    fn plan(id: &str, action: Action, runnable: bool) -> Plan {
        Plan {
            plan: "p1".into(),
            id: id.into(),
            action,
            facts: Facts {
                host: "box:/home/u/.mu".into(),
                source: Some("https://example/omp".into()),
                downloads: true,
                impacts: vec!["omp becomes the gateway".into()],
                ..Default::default()
            },
            runnable,
            guidance: Vec::new(),
        }
    }

    fn token(fx: &[Want], name: &str) -> u64 {
        fx.iter()
            .find_map(|w| match w {
                Want::Call { token, name: n, .. } if *n == name => Some(*token),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    fn pick_rows(fx: &[Want]) -> Vec<String> {
        fx.iter()
            .find_map(|w| match w {
                Want::Pick { rows, .. } => Some(rows.iter().map(|r| r.label.clone()).collect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no pick in {fx:?}"))
    }

    fn shown(entry: Entry) -> (Flow, Vec<Want>) {
        let mut f = Flow::new(entry);
        let fx = f.start();
        let t = token(&fx, DEPENDENCIES);
        let fx = f.reply(t, Ok(serde_json::to_value(deps()).unwrap()));
        (f, fx)
    }

    fn row_of(fx: &[Want], label: &str) -> usize {
        pick_rows(fx).iter().position(|l| l == label).unwrap_or_else(|| panic!("no row {label}: {fx:?}"))
    }

    #[test]
    fn the_list_says_what_is_in_use_and_what_is_only_available() {
        let (_, fx) = shown(Entry::Manage);
        let Want::Pick { rows, .. } = &fx[0] else { panic!("{fx:?}") };
        let detail = |l: &str| rows.iter().find(|r| r.label == l).unwrap().detail.clone();
        assert_eq!(detail("PI"), "in use 1.2.3");
        assert_eq!(detail("CODEX"), "available 1.2.3, not in use");
        assert_eq!(detail("OMP"), "not installed");
    }

    #[test]
    fn nothing_runs_until_the_plan_is_confirmed_and_the_plan_names_the_host() {
        let (mut f, fx) = shown(Entry::Manage);
        let fx = f.pick(Some(row_of(&fx, "OMP")));
        let fx = f.pick(Some(row_of(&fx, "Install OMP")));
        let t = token(&fx, DEPENDENCY_PLAN);
        let fx = f.reply(t, Ok(serde_json::to_value(plan("omp", Action::Install, true)).unwrap()));
        let [Want::Confirm { title, detail, ok }] = fx.as_slice() else { panic!("{fx:?}") };
        assert_eq!(title, "Install OMP on box:/home/u/.mu?");
        assert!(
            detail.starts_with("Host: box:/home/u/.mu") && detail.contains("- omp becomes the gateway"),
            "{detail}"
        );
        assert_eq!(*ok, "Install");
        assert!(!f.running());
        let fx = f.confirmed(false);
        assert!(!fx.iter().any(|w| matches!(w, Want::Call { .. })), "{fx:?}");
    }

    #[test]
    fn a_confirmed_run_shows_progress_cancels_and_offers_a_retry() {
        let (mut f, fx) = shown(Entry::Manage);
        let fx = f.pick(Some(row_of(&fx, "OMP")));
        let fx = f.pick(Some(row_of(&fx, "Install OMP")));
        let t = token(&fx, DEPENDENCY_PLAN);
        f.reply(t, Ok(serde_json::to_value(plan("omp", Action::Install, true)).unwrap()));
        let fx = f.confirmed(true);
        let t = token(&fx, DEPENDENCY_RUN);
        assert!(f.running());
        assert!(f.reply(t, Ok(Value::Null)).is_empty());
        let fx = f.step(Step::Output("fetching".into()));
        assert!(matches!(&fx[0], Want::Pick { context, .. } if context == "fetching"));
        let fx = f.pick(None);
        assert!(fx.iter().any(|w| matches!(w, Want::Call { name, .. } if *name == DEPENDENCY_CANCEL)), "{fx:?}");
        let fx = f.step(Step::Done(Err("cancelled".into())));
        assert_eq!(fx[0], Want::Fail("cancelled".into()));
        assert!(!f.running() && !f.ended());
        let rows = pick_rows(&fx);
        assert_eq!(rows, ["Try installing OMP again", "Back"]);
        let fx = f.pick(Some(0));
        assert_eq!(token(&fx, DEPENDENCY_PLAN), t + 1);
    }

    #[test]
    fn a_run_that_ends_before_its_reply_is_not_started_twice() {
        let (mut f, fx) = shown(Entry::Manage);
        let fx = f.pick(Some(row_of(&fx, "OMP")));
        let fx = f.pick(Some(row_of(&fx, "Install OMP")));
        let t = token(&fx, DEPENDENCY_PLAN);
        f.reply(t, Ok(serde_json::to_value(plan("omp", Action::Install, true)).unwrap()));
        let fx = f.confirmed(true);
        let t = token(&fx, DEPENDENCY_RUN);
        let fx = f.step(Step::Done(Ok("installed omp".into())));
        assert_eq!(fx[0], Want::Say("installed omp".into()));
        assert!(fx.contains(&Want::Refresh));
        assert!(f.reply(t, Ok(Value::Null)).is_empty());
    }

    #[test]
    fn a_gateway_installed_from_setup_resumes_its_sign_in() {
        let (mut f, fx) = shown(Entry::Setup);
        let fx = f.pick(Some(row_of(&fx, "Use the omp gateway")));
        let fx = f.pick(Some(row_of(&fx, "Install OMP")));
        let t = token(&fx, DEPENDENCY_PLAN);
        f.reply(t, Ok(serde_json::to_value(plan("omp", Action::Install, true)).unwrap()));
        let _ = f.confirmed(true);
        let fx = f.step(Step::Done(Ok("installed".into())));
        let t = token(&fx, DEPENDENCIES);
        let mut after = deps();
        after[2] = dep("omp", Source::Pinned, State::Ok, true, vec![Action::Update, Action::Remove]);
        after[3] = dep("pi", Source::Pinned, State::Missing, false, vec![Action::Install]);
        let fx = f.reply(t, Ok(serde_json::to_value(after).unwrap()));
        assert_eq!(fx, [Want::Login(LoginTarget::Gateway(None))]);
        assert!(f.ended());
    }

    #[test]
    fn adding_a_second_backend_must_not_sign_in_to_the_first() {
        let (mut f, fx) = shown(Entry::Setup);
        let fx = f.pick(Some(row_of(&fx, "Use the omp gateway")));
        let fx = f.pick(Some(row_of(&fx, "Install OMP")));
        f.reply(token(&fx, DEPENDENCY_PLAN), Ok(json!(plan("omp", Action::Install, true))));
        f.confirmed(true);
        let fx = f.step(Step::Done(Ok("installed".into())));
        let mut after = deps();
        after[2] = dep("omp", Source::Pinned, State::Ok, false, vec![Action::Activate]);
        let fx = f.reply(token(&fx, DEPENDENCIES), Ok(json!(after)));
        let t = token(&fx, DEPENDENCY_PLAN);
        let fx = f.reply(t, Ok(json!(plan("omp", Action::Activate, true))));
        assert!(matches!(fx.as_slice(), [Want::Confirm { ok: "Use It", .. }]));
        assert!(!f.confirmed(false).iter().any(|w| matches!(w, Want::Login(_))));
    }

    #[test]
    fn an_installed_gateway_that_is_not_in_use_is_activated_after_confirmation() {
        let (mut f, fx) = shown(Entry::Setup);
        f.deps[2] = dep("omp", Source::Pinned, State::Ok, false, vec![Action::Activate, Action::Remove]);
        let fx2 = f.show();
        let _ = fx;
        let fx = f.pick(Some(row_of(&fx2, "Use the omp gateway")));
        let fx = f.pick(Some(row_of(&fx, "Use OMP")));
        let t = token(&fx, DEPENDENCY_PLAN);
        let fx = f.reply(t, Ok(serde_json::to_value(plan("omp", Action::Activate, true)).unwrap()));
        assert!(matches!(&fx[0], Want::Confirm { ok: "Use It", .. }), "{fx:?}");
    }

    #[test]
    fn an_external_app_that_is_missing_shows_the_vendors_steps_and_checks_again() {
        let (mut f, fx) = shown(Entry::Setup);
        let fx = f.pick(Some(row_of(&fx, "Use CLAUDE")));
        let fx = f.pick(Some(row_of(&fx, "How to install CLAUDE")));
        let said = fx.iter().find_map(|w| if let Want::Say(s) = w { Some(s.clone()) } else { None }).unwrap();
        assert!(said.contains("curl https://x | sh") && said.contains("never by mu"), "{said}");
        let t = token(&fx, DEPENDENCIES);
        let mut now = deps();
        now[0] = dep("claude", Source::External, State::Ok, false, vec![]);
        let fx = f.reply(t, Ok(serde_json::to_value(now).unwrap()));
        assert_eq!(fx, [Want::Login(LoginTarget::ClaudeCode)]);
        assert!(f.ended());
    }

    #[test]
    fn an_external_app_that_works_goes_straight_to_its_sign_in() {
        let (mut f, fx) = shown(Entry::Setup);
        let fx = f.pick(Some(row_of(&fx, "Use CODEX")));
        let fx = f.pick(Some(row_of(&fx, "Sign in to CODEX")));
        assert_eq!(fx, [Want::Login(LoginTarget::Codex)]);
    }

    #[test]
    fn an_existing_endpoint_leads_to_the_custom_endpoint_panel() {
        let (mut f, fx) = shown(Entry::Setup);
        let fx = f.pick(Some(row_of(&fx, "I already have an endpoint or gateway")));
        assert!(matches!(&fx[0], Want::Say(s) if s.contains("MU_GATEWAY_URL")));
        assert_eq!(fx[1], Want::Login(LoginTarget::CustomProvider(None)));
    }

    #[test]
    fn a_plan_with_nothing_to_run_shows_its_guidance_and_returns() {
        let (mut f, fx) = shown(Entry::Manage);
        let fx = f.pick(Some(row_of(&fx, "PI")));
        let fx = f.pick(Some(row_of(&fx, "Update PI")));
        let t = token(&fx, DEPENDENCY_PLAN);
        let mut p = plan("pi", Action::Update, false);
        p.guidance = vec!["do it yourself".into()];
        let fx = f.reply(t, Ok(serde_json::to_value(p).unwrap()));
        assert!(matches!(&fx[0], Want::Say(s) if s.contains("do it yourself")), "{fx:?}");
        assert!(matches!(&fx[1], Want::Pick { .. }));
    }

    #[test]
    fn an_old_agent_that_does_not_know_the_call_ends_the_flow_with_its_error() {
        let mut f = Flow::new(Entry::Manage);
        let t = token(&f.start(), DEPENDENCIES);
        let fx = f.reply(t, Err("the host has no call dependencies".into()));
        assert!(matches!(&fx[0], Want::Fail(e) if e.contains("no call dependencies")));
        assert!(f.ended());
    }

    #[test]
    fn esc_goes_back_a_screen_then_leaves() {
        let (mut f, fx) = shown(Entry::Setup);
        let fx = f.pick(Some(row_of(&fx, "Use CLAUDE")));
        assert!(pick_rows(&fx).contains(&"Back".to_string()));
        let fx = f.pick(None);
        assert!(pick_rows(&fx).iter().any(|l| l == "Use CLAUDE"));
        assert_eq!(f.pick(None), [Want::Closed]);
        assert!(f.ended());
    }

    #[test]
    fn a_stale_reply_is_dropped() {
        let mut f = Flow::new(Entry::Manage);
        let t = token(&f.start(), DEPENDENCIES);
        assert!(f.reply(t + 5, Ok(json!([]))).is_empty());
        assert!(!f.reply(t, Ok(json!([]))).is_empty());
    }
}
