use crate::bridge::HostProxy;
use crate::keys::{self, UsageAction};
use crate::pane::Pane;
use crate::theme::Theme;
use crate::ux::gone;
use crate::views::usage::{self, Actions, Data, RANGES, TABS, Tab};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, KeyDownEvent, ScrollHandle, StyleRefinement, Task, Window};
use mu_common::paths::Home;
use mu_front::host::usage::{
    MergedUsage, USAGE, UsageArgs, UsageRange, UsageReply, merge_usage,
    remote::{self, Issue},
};
use mu_front::host::{decode, encode};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

#[derive(Default)]
pub(crate) struct Reports {
    replies: BTreeMap<Option<String>, UsageReply>,
    errors: BTreeMap<Option<String>, Issue>,
    pub(crate) merged: MergedUsage,
    busy: bool,
}

impl Reports {
    pub(crate) fn retain(&mut self, seen: &BTreeSet<Option<String>>) -> bool {
        let before = self.replies.len();
        self.replies.retain(|name, _| seen.contains(name));
        self.errors.retain(|name, _| seen.contains(name));
        let changed = self.replies.len() != before;
        if changed {
            self.merged = merge_usage(self.replies.values().cloned());
        }
        changed
    }

    pub(crate) fn receive(&mut self, report: Report) -> bool {
        match report {
            Some((name, result)) => self.answer(name, result),
            None => std::mem::take(&mut self.busy),
        }
    }

    fn answer(&mut self, name: Option<String>, result: Result<UsageReply, Issue>) -> bool {
        match result {
            Ok(reply) => {
                let cleared_error = self.errors.remove(&name).is_some();
                if self.replies.get(&name) != Some(&reply) {
                    self.replies.insert(name, reply);
                    self.merged = merge_usage(self.replies.values().cloned());
                    return true;
                }
                cleared_error
            }
            Err(why) => self.errors.insert(name, why.clone()).as_ref() != Some(&why),
        }
    }
}

pub(crate) struct UsagePanel {
    theme: Theme,
    home: Home,
    host: HostProxy,
    scope: String,
    hints: bool,
    tab: Tab,
    range: UsageRange,
    reports: Reports,
    pane: Entity<Pane<Self>>,
    scroll: ScrollHandle,
    request: Option<Task<()>>,
}

impl UsagePanel {
    pub(crate) fn new(theme: Theme, home: Home, host: HostProxy, hints: bool, cx: &mut Context<Self>) -> Self {
        let scope = format!("Profile: {}", home.profile().unwrap_or("default"));
        let mut panel = Self {
            theme,
            home,
            host,
            scope,
            hints,
            tab: Tab::Limits,
            range: UsageRange::Days7,
            reports: Reports::default(),
            pane: Pane::new("usage-panel", &cx.entity(), Self::draw, cx),
            scroll: ScrollHandle::new(),
            request: None,
        };
        panel.query(cx);
        panel
    }

    pub(crate) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub(crate) fn set_hints(&mut self, hints: bool, cx: &mut Context<Self>) {
        if self.hints != hints {
            self.hints = hints;
            cx.notify();
        }
    }

    fn query(&mut self, cx: &mut Context<Self>) {
        self.request = None;
        self.reports = Reports { busy: true, ..Reports::default() };
        let (tx, mut rx) = unbounded_channel();
        let (home, host, range) = (self.home.clone(), self.host.clone(), self.range);
        match crate::io::connect(move || async move {
            tokio::select! {
                _ = tx.closed() => {},
                () = query_all(home, Query::Panel(host, range), tx.clone()) => {},
            }
        }) {
            Ok(()) => {
                self.request = Some(cx.spawn(async move |this, cx| {
                    while let Some(report) = rx.recv().await {
                        gone::update(&this, cx, |this, cx| {
                            if this.reports.receive(report) {
                                cx.notify();
                            }
                        });
                    }
                    gone::update(&this, cx, |this, cx| {
                        if std::mem::take(&mut this.reports.busy) {
                            cx.notify();
                        }
                    });
                }));
            }
            Err(e) => {
                self.reports.busy = false;
                self.reports.errors.insert(None, Issue::Failed(e.to_string()));
            }
        }
        cx.notify();
    }

    pub(crate) fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.scroll.set_offset(gpui::Point::default());
            cx.notify();
        }
    }

    fn cycle_tab(&mut self, step: usize, cx: &mut Context<Self>) {
        let i = self.tab.index();
        self.select_tab(TABS[(i + step) % TABS.len()], cx);
    }

    fn select_range(&mut self, range: UsageRange, cx: &mut Context<Self>) {
        if self.range != range {
            self.range = range;
            self.scroll.set_offset(gpui::Point::default());
            self.query(cx);
        }
    }

    pub(crate) fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        match keys::key_of(&ev.keystroke).as_ref().and_then(keys::usage_action) {
            Some(UsageAction::Tab(i)) => self.select_tab(TABS[i], cx),
            Some(UsageAction::NextTab) => self.cycle_tab(1, cx),
            Some(UsageAction::PrevTab) => self.cycle_tab(TABS.len() - 1, cx),
            Some(UsageAction::Range(i)) => self.select_range(RANGES[i], cx),
            Some(UsageAction::Refresh) => self.query(cx),
            _ if keys::scroll_handle_key(&self.scroll, ev) => cx.notify(),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn draw(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = cx.weak_entity();
        let range = tab.clone();
        let refresh = tab.clone();
        let actions = Actions {
            tab: Rc::new(move |i, _, cx| {
                gone::update(&tab, cx, |this, cx| this.select_tab(TABS[i], cx));
            }),
            range: Rc::new(move |i, _, cx| {
                gone::update(&range, cx, |this, cx| this.select_range(RANGES[i], cx));
            }),
            refresh: Rc::new(move |_, cx| {
                gone::update(&refresh, cx, |this, cx| this.query(cx));
            }),
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let issues = self.reports.errors.iter().map(|(key, issue)| {
            let host = self.reports.replies.get(key).map(|reply| reply.host.as_str()).filter(|host| !host.is_empty());
            (host.or(key.as_deref()).unwrap_or("This computer"), issue)
        });
        let limits_errors = if self.tab == Tab::Limits { self.reports.merged.limits_errors.as_slice() } else { &[] };
        let notes = mu_front::host::usage::view::host_notes(issues, limits_errors);
        usage::render(
            &self.theme,
            &Data {
                tab: self.tab,
                range: self.range,
                merged: &self.reports.merged,
                busy: self.reports.busy,
                notes: &notes,
                now,
                scope: &self.scope,
                hints: self.hints,
            },
            actions,
            &self.scroll,
        )
    }
}

impl Render for UsagePanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Pane::element(&self.pane, StyleRefinement::default().size_full())
    }
}

// `None` follows the last report, after every host task has returned.
pub(crate) type Report = Option<(Option<String>, Result<UsageReply, Issue>)>;

pub(crate) enum Query {
    Panel(HostProxy, UsageRange),
    Limits(String),
}

/// Background limits refreshes never attach to an agent.
pub(crate) async fn query_all(home: Home, query: Query, tx: UnboundedSender<Report>) {
    let mut tasks = JoinSet::new();
    let local = tx.clone();
    let range = match query {
        Query::Panel(host, range) => {
            tasks.spawn_local(async move {
                for refresh_limits in [false, true] {
                    let args = UsageArgs { range, refresh_limits, limits_only: false };
                    let reply = tokio::time::timeout(Duration::from_secs(75), host.call(USAGE, encode(&args))).await;
                    let result =
                        decode(reply.unwrap_or_else(|_| Err("Usage request timed out".into()))).map_err(Issue::Failed);
                    let failed = result.is_err();
                    gone::send(local.send(Some((None, result))));
                    if failed {
                        break;
                    }
                }
            });
            Some(range)
        }
        Query::Limits(command) => {
            tasks.spawn_local(remote::query_link(
                home.clone(),
                remote::Target::Host(command),
                None,
                move |result, _| {
                    gone::send(local.send(Some((None, result))));
                },
            ));
            None
        }
    };
    for (name, target) in remote::discover(&home).await {
        if range.is_none() && matches!(target, remote::Target::Observer { .. }) {
            continue;
        }
        let (tx, home) = (tx.clone(), home.clone());
        tasks.spawn_local(remote::query_link(home, target, range, move |result, _| {
            gone::send(tx.send(Some((Some(name.clone()), result))));
        }));
    }
    while let Some(result) = tasks.join_next().await {
        if let Err(e) = result {
            gone::send(tx.send(Some((Some("Usage".into()), Err(Issue::Failed(e.to_string()))))));
        }
    }
    gone::send(tx.send(None));
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::host::usage::{UsageStats, UsageTotals};

    #[test]
    fn fresh_reports_replace_cached_totals_and_an_error_keeps_prior_data() {
        let reply = |host: &str, cost| UsageReply {
            host: host.into(),
            stats: UsageStats { totals: UsageTotals { cost, ..Default::default() }, ..Default::default() },
            limits: None,
            limits_error: None,
        };
        let local = None;
        let remote = Some("remote".into());
        let mut reports = Reports { busy: true, ..Reports::default() };
        assert!(reports.answer(local, Ok(reply("local", 2.0))));
        assert!(reports.answer(remote.clone(), Ok(reply("remote", 4.0))));
        assert_eq!(reports.merged.stats.totals.cost, 6.0);
        assert!(reports.answer(None, Ok(reply("local", 3.0))));
        assert!(reports.answer(remote.clone(), Err(Issue::Failed("offline".into()))));
        assert_eq!(reports.merged.stats.totals.cost, 7.0);
        assert_eq!(reports.errors.get(&remote), Some(&Issue::Failed("offline".into())));
        assert!(reports.busy);
        assert!(reports.receive(None));
        assert!(!reports.busy);
        assert!(reports.answer(remote.clone(), Ok(reply("remote", 4.0))));
        assert!(reports.errors.is_empty());
        assert!(!reports.answer(remote, Ok(reply("remote", 4.0))));
    }
}
