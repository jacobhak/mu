//! One limits refresh per profile, shared by its windows.

use super::*;
use crate::usage_panel::{Query, Report, Reports, query_all};
use gpui::Task;
use mu_front::host::usage::AccountLimits;
use mu_front::limits::{QUOTA_REFRESH, QUOTA_TICK};

pub(crate) struct Quotas {
    home: Home,
    reports: Reports,
    /// The hosts that have reported in the round in progress.
    seen: BTreeSet<Option<String>>,
    accounts: Vec<AccountLimits>,
    request: Option<Task<()>>,
    _timer: Task<()>,
}

impl Quotas {
    pub(crate) fn new(home: Home, cx: &mut Context<Self>) -> Self {
        let _timer = cx.spawn(async move |this, cx| {
            let mut since = Duration::ZERO;
            loop {
                cx.background_executor().timer(QUOTA_TICK).await;
                since += QUOTA_TICK;
                let due = since >= QUOTA_REFRESH;
                if due {
                    since = Duration::ZERO;
                }
                let alive = this.update(cx, |this, cx| {
                    if due {
                        this.query(cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut quotas = Self {
            home,
            reports: Reports::default(),
            seen: BTreeSet::new(),
            accounts: Vec::new(),
            request: None,
            _timer,
        };
        quotas.query(cx);
        quotas
    }

    /// Starts a round, which replaces one still waiting on a host.
    fn query(&mut self, cx: &mut Context<Self>) {
        self.seen.clear();
        let (tx, mut rx) = unbounded_channel();
        let home = self.home.clone();
        let query = Query::Limits(launch::host_link(&launch::Mu::new(&home)).command);
        ux::best_effort(crate::io::connect(move || async move {
            tokio::select! {
                _ = tx.closed() => {},
                () = query_all(home, query, tx.clone()) => {},
            }
        }));
        self.request = Some(cx.spawn(async move |this, cx| {
            while let Some(report) = rx.recv().await {
                ux::gone::update(&this, cx, |this, cx| this.receive(report, cx));
            }
        }));
    }

    fn receive(&mut self, report: Report, cx: &mut Context<Self>) {
        let changed = match report {
            Some((name, result)) => {
                self.seen.insert(name.clone());
                self.reports.receive(Some((name, result)))
            }
            None => self.reports.retain(&self.seen),
        };
        if !changed {
            return;
        }
        let mut accounts: Vec<_> = self
            .reports
            .merged
            .limits
            .iter()
            .flat_map(|snapshot| &snapshot.accounts)
            .filter(|account| !account.limits.is_empty())
            .cloned()
            .collect();
        accounts.sort_by(|a, b| (&a.provider, &a.account_label).cmp(&(&b.provider, &b.account_label)));
        if accounts != self.accounts {
            self.accounts = accounts;
            cx.notify();
        }
    }
}

impl Shell {
    pub fn start_quotas(&mut self, cx: &mut Context<Self>) {
        let quotas = self.hub.update(cx, |h, cx| h.quotas(cx));
        let mut had_accounts = !quotas.read(cx).accounts.is_empty();
        let sub = cx.observe(&quotas, move |this, quotas, cx| {
            let has_accounts = !quotas.read(cx).accounts.is_empty();
            if had_accounts || has_accounts || this.sessions.values().any(|v| v.read(cx).agent().status.usage.is_some())
            {
                cx.notify();
            }
            had_accounts = has_accounts;
        });
        self.quotas = Some((quotas, sub));
        cx.notify();
    }

    pub(crate) fn quota_accounts<'a>(&'a self, cx: &'a App) -> &'a [AccountLimits] {
        match &self.quotas {
            Some((quotas, _)) => &quotas.read(cx).accounts,
            None => &[],
        }
    }
}
