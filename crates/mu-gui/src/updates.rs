//! Software updates are shared by the windows of a profile, just like its session sources.
use crate::hub::{Hub, HubEvent};
use crate::keys::Run;
use crate::theme::{Theme, metrics, ty};
use crate::ux::{
    self,
    buttons::{self, ButtonFocus, ButtonItem, ButtonKey, OnPress},
    press::KeyRoute,
};
use crate::views::{self, form_group, form_row, meta, ui};
use crate::zoom::{self, pt};
use crate::{guard, launch};
use gpui::{
    App, Bounds, Context, Div, Entity, FocusHandle, KeyDownEvent, TitlebarOptions, Window, WindowBounds, WindowOptions,
    div, prelude::*, size,
};
use mu_common::paths::Home;
use mu_front::host::sessions::{ACTION_WAIT, MAINTAIN_WAIT, Maintain, run_action};
use serde_json::Value;
use std::{collections::BTreeMap, rc::Rc, time::Instant};

type Dismissed = BTreeMap<Option<String>, BTreeMap<&'static str, String>>;

#[derive(Default)]
struct Dismissals(BTreeMap<std::path::PathBuf, Dismissed>);
impl gpui::Global for Dismissals {}

#[derive(Default)]
pub struct Software {
    pub automatic: bool,
    busy: bool,
    machines: BTreeMap<Option<String>, Machine>,
    dismissed: Dismissed,
}
struct Machine {
    checked: Instant,
    rows: Vec<Row>,
    update: Option<Vec<String>>,
}
struct Row {
    name: &'static str,
    runtime: Option<&'static str>,
    detail: String,
    available: Option<String>,
}
impl Software {
    pub fn for_profile(home: &Home, cx: &App) -> Self {
        let mut software = Self::default();
        if let Some(saved) = cx.try_global::<Dismissals>().and_then(|d| d.0.get(&home.profile_home())) {
            software.dismissed.clone_from(saved);
        }
        software
    }
    pub fn count(&self) -> usize {
        self.machines.values().flat_map(|m| &m.rows).filter(|r| r.available.is_some()).count()
    }
    pub fn notice_count(&self) -> usize {
        for (host, m) in &self.machines {
            for r in &m.rows {
                if let Some(version) = &r.available
                    && self.dismissed.get(host).and_then(|versions| versions.get(r.name)) != Some(version)
                {
                    return self.count();
                }
            }
        }
        0
    }
    fn dismiss(&mut self, home: &Home, cx: &mut App) {
        for (host, m) in &self.machines {
            for r in &m.rows {
                if let Some(version) = &r.available {
                    self.dismissed.entry(host.clone()).or_default().insert(r.name, version.clone());
                }
            }
        }
        cx.default_global::<Dismissals>().0.insert(home.profile_home(), self.dismissed.clone());
    }
    fn actions(&self) -> Vec<Action> {
        let mut actions = vec![Action::Check];
        if self.count() > 0 {
            actions.push(Action::All);
        }
        for (host, m) in &self.machines {
            for r in &m.rows {
                if r.available.is_some() {
                    actions.push(Action::One(host.clone(), r.runtime));
                }
            }
        }
        actions
    }
}
fn release_label(tag: &str) -> &str {
    if let Some((date, sha)) = tag.strip_prefix("mu-").and_then(|s| s.split_once('-'))
        && date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
        && sha.len() == 40
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return &tag[..tag.len() - sha.len() + mu_base::git::short_sha(sha).len()];
    }
    tag
}

fn rows(status: &Value, can_update: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    for (name, runtime) in
        [("mu", None), ("Claude Code", Some("claude")), ("Codex", Some("codex")), ("Antigravity", Some("antigravity"))]
    {
        let info = match runtime {
            None => &status["update"],
            Some(key) => {
                let Some(v) = status["runtimes"].get(key) else { continue };
                v
            }
        };
        let version =
            if runtime.is_some() { &info["version"] } else { &status["version"] }.as_str().unwrap_or("Unknown");
        let latest = info[if runtime.is_some() { "latest" } else { "tag" }].as_str();
        let available = latest.filter(|_| can_update && info["status"] == "available").map(str::to_owned);
        let (version, latest) = if runtime.is_none() {
            let version = version.split_once(" oh-my-pi crates ").map_or(version, |(mu, _)| mu);
            (release_label(version), latest.map(release_label))
        } else {
            (version, latest)
        };
        let state = info["status"].as_str();
        let detail = match (state, latest) {
            (Some("available"), Some(v)) => format!("{version} → {v}{}", if can_update { "" } else { " · Read only" }),
            (Some("up_to_date"), _) => format!("{version} · Up to date"),
            (Some("dev"), _) => format!("{version} · Development build"),
            _ => {
                info["reason"].as_str().or(status["error"].as_str()).unwrap_or("Could not check for updates").to_owned()
            }
        };
        rows.push(Row { name, runtime, detail, available });
    }
    rows
}

#[derive(Clone, PartialEq)]
enum Action {
    Check,
    All,
    One(Option<String>, Option<&'static str>),
}

fn commands(remote: Option<&Maintain>) -> (Vec<String>, Option<Vec<String>>) {
    if let Some(m) = remote {
        let mut status = m.status.clone().expect("only hosts offering status are checked");
        if !status.iter().any(|a| a == "--json") {
            status.push("--json".into());
        }
        return (status, m.update.clone().filter(|v| !v.is_empty()));
    }
    let update = vec![launch::mu_binary().display().to_string(), "update".into()];
    let mut status = update.clone();
    status.extend(["--check".into(), "--json".into()]);
    (status, Some(update))
}

fn install_software(home: &Home, argv: &[String]) -> Result<String, String> {
    run(home, argv, true)
}

fn run(home: &Home, argv: &[String], install: bool) -> Result<String, String> {
    let rt = mu_base::runtime::current_thread_runtime().map_err(|e| e.to_string())?;
    rt.block_on(run_action(home, argv, None, None, if install { MAINTAIN_WAIT } else { ACTION_WAIT }))
}

impl Hub {
    pub(crate) fn dismiss_updates(&mut self, cx: &mut Context<Self>) {
        self.software.dismiss(&self.home, cx);
        cx.emit(HubEvent::Changed);
    }
    pub fn check_software(&mut self, cx: &mut Context<Self>) {
        if self.software.busy {
            return;
        }
        let remotes = &self.roster().maintain;
        let removed = self.software.machines.keys().any(|k| k.as_ref().is_some_and(|h| !remotes.contains_key(h)));
        if removed {
            let keep = self.roster().maintain.clone();
            self.software.machines.retain(|k, _| k.as_ref().is_none_or(|h| keep.contains_key(h)));
            cx.notify();
            cx.emit(HubEvent::Changed);
        }
        if self.software.automatic {
            self.refresh_updates(false, cx);
        }
    }
    fn refresh_updates(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.software.busy {
            return;
        }
        let hosts = std::iter::once((None, None)).chain(
            self.roster()
                .maintain
                .iter()
                .filter(|(_, m)| m.status.as_ref().is_some_and(|s| !s.is_empty()))
                .map(|(h, m)| (Some(h.clone()), Some(m))),
        );
        let jobs: Vec<_> = hosts
            .filter(|(h, _)| {
                force
                    || self
                        .software
                        .machines
                        .get(h)
                        .is_none_or(|m| m.checked.elapsed() >= mu_front::limits::UPDATE_INTERVAL)
            })
            .map(|(h, m)| (h, commands(m)))
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.software.busy = true;
        cx.notify();
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            let mut checks = Vec::new();
            for (host, (status, update)) in jobs {
                let home = home.clone();
                checks.push(guard::spawn(cx.background_executor(), move || {
                    let v = run(&home, &status, false)
                        .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()))
                        .unwrap_or_else(|e| serde_json::json!({"error":e}));
                    (host, Machine { checked: Instant::now(), rows: rows(&v, update.is_some()), update })
                }));
            }
            for check in checks {
                let (host, m) = check.await;
                ux::gone::update(&this, cx, |h, cx| {
                    h.software.machines.insert(host, m);
                    cx.notify();
                    cx.emit(HubEvent::Changed);
                });
            }
            ux::gone::update(&this, cx, |h, cx| {
                h.software.busy = false;
                cx.notify();
            });
        })
        .detach();
    }
    fn install(&mut self, action: Action, _confirmed: ux::Confirmed, cx: &mut Context<Self>) {
        if self.software.busy {
            return;
        }
        let mut jobs = Vec::new();
        for (host, m) in &self.software.machines {
            let Some(cmd) = &m.update else { continue };
            if let Some(h) = host
                && self.roster().maintain.get(h).and_then(|m| m.update.as_ref()) != Some(cmd)
            {
                continue;
            }
            // Replace mu last: the installer can replace the bundled runtime launcher too.
            for (i, r) in m.rows.iter().enumerate().rev() {
                if r.available.is_none() || !(action == Action::All || action == Action::One(host.clone(), r.runtime)) {
                    continue;
                }
                let mut argv = cmd.clone();
                if let Some(runtime) = r.runtime {
                    argv.extend(["--runtime".into(), runtime.into()]);
                }
                if host.is_some() && !argv.iter().any(|s| s == "--json") {
                    argv.push("--json".into());
                }
                jobs.push((host.clone(), i, argv));
            }
        }
        self.software.busy = true;
        cx.notify();
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            for (host, i, argv) in jobs {
                let home = home.clone();
                let result = guard::spawn(cx.background_executor(), move || install_software(&home, &argv)).await;
                ux::gone::update(&this, cx, |h, cx| {
                    if let Some(m) = h.software.machines.get_mut(&host) {
                        let r = &mut m.rows[i];
                        r.available = None;
                        match result {
                            Ok(text)
                                if host.is_some()
                                    && serde_json::from_str::<Value>(&text).is_ok_and(|v| {
                                        matches!(v["status"].as_str(), Some("unsupported" | "skipped" | "failed"))
                                    }) =>
                            {
                                r.detail = "Update unavailable".into()
                            }
                            Ok(_) => {
                                r.detail = if host.is_none() && r.runtime.is_none() {
                                    "Restart mu to finish"
                                } else {
                                    "Updater finished · Check again to verify"
                                }
                                .into();
                            }
                            Err(e) => r.detail = format!("Update failed: {e}"),
                        }
                    }
                    cx.notify();
                    cx.emit(HubEvent::Changed);
                });
            }
            ux::gone::update(&this, cx, |h, cx| {
                h.software.busy = false;
                cx.notify();
            });
        })
        .detach();
    }
}

struct Panel {
    hub: Entity<Hub>,
    theme: Theme,
    zoom: u16,
    focus: FocusHandle,
    buttons: ButtonFocus,
}
impl Panel {
    fn activate(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.hub.read(cx).software.busy {
            return;
        }
        if a == Action::Check {
            self.hub.update(cx, |h, cx| h.refresh_updates(true, cx));
            return;
        }
        let label = if a == Action::All { "Update All" } else { "Update" };
        let alert = ux::Alert::new(
            "Install software updates?",
            "Updating mu on a remote can restart agents there. Restart this app after updating local mu.",
            label,
        );
        ux::confirm(window, cx, alert, move |s, token, _, cx| s.hub.update(cx, |h, cx| h.install(a, token, cx)));
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = crate::keys::key_of(&event.keystroke) else { return };
        let actions = self.hub.read(cx).software.actions();
        match self.buttons.key(&key, actions.len(), false) {
            Some(ButtonKey::Cancel) => window.remove_window(),
            Some(ButtonKey::Moved) => cx.notify(),
            Some(ButtonKey::Activate(i)) => self.activate(actions[i].clone(), window, cx),
            None => return,
        }
        cx.stop_propagation();
    }
}
impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        zoom::apply(window, self.zoom);
        let weak = cx.weak_entity();
        let press: OnPress<Action> = Rc::new(move |a, w, cx| ux::gone::update(&weak, cx, |s, cx| s.activate(a, w, cx)));
        panel(&self.theme, &self.hub.read(cx).software, self.buttons, Some(&press))
            .key_context("window updates")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            // The app-wide close handler only knows about main windows.
            .on_action(cx.listener(|_, run: &Run, window, cx| {
                if run.ctx == "window" && matches!(run.name, "close_tile" | "close_window") {
                    window.remove_window();
                } else {
                    cx.propagate();
                }
            }))
    }
}
fn panel(t: &Theme, s: &Software, focus: ButtonFocus, press: Option<&OnPress<Action>>) -> Div {
    let actions = s.actions();
    let active = focus.active(actions.len());
    let controls = |indexes: Vec<usize>| {
        let selected = indexes.iter().position(|i| Some(*i) == active);
        let items = indexes
            .into_iter()
            .map(|i| ButtonItem {
                label: match actions[i] {
                    Action::Check => "Check Again",
                    Action::All => "Update All",
                    Action::One(..) => "Update",
                }
                .into(),
                action: actions[i].clone(),
                id: ("software", i),
                selector: None,
                key: KeyRoute::Nav("Tab and Return"),
            })
            .collect();
        buttons::row(t, selected.is_some(), selected.map_or_else(ButtonFocus::default, ButtonFocus::at), items, press)
    };
    let header = if s.busy {
        div().child(views::icon(views::Icon::Loader, ty::BODY, t.secondary))
    } else {
        controls(if s.count() > 0 { vec![0, 1] } else { vec![0] })
    };
    let mut body = div().id("software-list").overflow_y_scroll().flex_1().min_h_0();
    let mut i = 2;
    for (host, m) in &s.machines {
        let lines = m
            .rows
            .iter()
            .map(|r| {
                let label = div().flex_none().child(r.name);
                let detail = meta(t).flex_1().min_w_0().text_right().child(r.detail.clone());
                let mut row = ui(t)
                    .flex()
                    .items_center()
                    .gap(pt(metrics::PAD))
                    .min_h(pt(metrics::CONTROL_H))
                    .px(pt(metrics::PAD))
                    .py(pt(metrics::GRID))
                    .child(label)
                    .child(detail);
                if r.available.is_some() && !s.busy {
                    row = row.child(controls(vec![i]).flex_none());
                    i += 1;
                }
                row.into_any_element()
            })
            .collect();
        body = body
            .child(views::small(t).p(pt(metrics::GRID)).child(host.clone().unwrap_or_else(|| "This computer".into())))
            .child(form_group(t, lines));
    }
    ui(t)
        .size_full()
        .bg(t.window)
        .flex()
        .flex_col()
        .p(pt(metrics::PAD))
        .gap(pt(metrics::STACK))
        .child(form_row(t, "Software Updates", header))
        .child(body)
}
pub fn open(hub: Entity<Hub>, theme: Theme, zoom: u16, cx: &mut App) -> Result<(), String> {
    let bounds =
        Bounds::centered(None, size(zoom::px_at(zoom, metrics::FLOAT_W), zoom::px_at(zoom, metrics::FLOAT_H)), cx);
    if hub.read(cx).software.machines.is_empty() {
        hub.update(cx, |h, cx| h.refresh_updates(true, cx));
    }
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(bounds.size),
            titlebar: Some(TitlebarOptions { title: Some("Software Updates".into()), ..Default::default() }),
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.observe(&hub, |_: &mut Panel, _, cx| cx.notify()).detach();
                cx.observe_window_activation(window, |_, _, cx| cx.notify()).detach();
                Panel { hub, theme, zoom, focus, buttons: ButtonFocus::at(0) }
            })
        },
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}
#[test]
fn available_mu_shows_the_installed_build_and_short_release_without_dependency_versions() {
    let status = serde_json::json!({
        "version":"0.1.0 (b3b60b0b80c0) oh-my-pi crates 19.4.5",
        "update":{"status":"available","tag":"mu-20261215-92f9e2cce42cac5abcecd9f85e6b5403e2f68b30"},
        "runtimes":{"codex":{"version":"0.177.4","latest":"0.179.0","status":"available"}}
    });
    let r = rows(&status, true);
    assert_eq!(r[0].detail, "0.1.0 (b3b60b0b80c0) → mu-20261215-92f9e2c");
    assert_eq!(
        (r[1].name, r[1].runtime, r[1].detail.as_str(), r[1].available.as_deref()),
        ("Codex", Some("codex"), "0.177.4 → 0.179.0", Some("0.179.0"))
    );
}

#[gpui::test]
fn dismissed_updates_stay_reviewable_and_only_new_offers_restore_the_notice(cx: &mut gpui::TestAppContext) {
    let home = Home::at(std::path::Path::new("/test"));
    let machine = |tag: &str| Machine {
        checked: Instant::now(),
        rows: rows(&serde_json::json!({"update":{"status":"available","tag":tag}}), true),
        update: None,
    };
    let mut s = Software::default();
    s.machines.insert(None, machine("2"));
    cx.update(|cx| s.dismiss(&home, cx));
    let mut other = cx.update(|cx| Software::for_profile(&home.clone().with_profile(Some("work".into())), cx));
    other.machines.insert(None, machine("2"));
    assert_eq!(other.notice_count(), 1);
    let mut s = cx.update(|cx| Software::for_profile(&home, cx));
    s.machines.insert(None, machine("2"));
    assert_eq!(s.notice_count(), 0);
    assert!(s.actions().contains(&Action::All));
    s.machines.insert(Some("dev".into()), machine("2"));
    assert_eq!(s.notice_count(), 2);
    cx.update(|cx| s.dismiss(&home, cx));
    s.machines.remove(&None);
    assert_eq!(s.notice_count(), 0);
    s.machines.insert(Some("dev".into()), machine("3"));
    assert_eq!(s.notice_count(), 1);
}
#[cfg(feature = "shots")]
pub fn scene(t: &Theme, busy: bool) -> Div {
    let v = serde_json::json!({
        "version":"0.1.0 (b3b60b0b80c0) oh-my-pi crates 19.4.5",
        "update":{"status":"available","tag":"mu-20261215-92f9e2cce42cac5abcecd9f85e6b5403e2f68b30"},
        "runtimes":{"claude":{"version":"2.1.5","status":"up_to_date"},"antigravity":{"status":"available","version":"1.5.28","latest":"1.5.29"}}
    });
    let mut s = Software { busy, ..Default::default() };
    for host in [None, Some("dev".to_string())] {
        s.machines.insert(host, Machine { checked: Instant::now(), rows: rows(&v, true), update: None });
    }
    panel(t, &s, ButtonFocus::at(0), None)
}
