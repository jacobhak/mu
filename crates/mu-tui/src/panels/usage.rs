use crate::text::line::{Line, line_width, plain, span, truncate};
use crate::theme::{self, Role};
use crate::widgets::frame::Frame;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mu_front::host::usage::{
    MergedUsage, UsageRange, UsageReply, merge_usage,
    remote::Issue,
    view::{self, Metric, Severity},
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const RANGES: [UsageRange; 4] = [UsageRange::Hours24, UsageRange::Days7, UsageRange::Days30, UsageRange::Days90];
const TABS: [&str; 3] = ["Limits", "Cost", "Tokens"];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HostKey {
    Local,
    Attached,
    Remote(String),
}

impl HostKey {
    fn label(&self) -> &str {
        match self {
            Self::Local => "This computer",
            Self::Attached => "Attached host",
            Self::Remote(name) => name,
        }
    }
}

pub struct UsagePanel {
    tab: usize,
    range: usize,
    scroll: usize,
    request: Option<Uuid>,
    discovering: bool,
    pending: BTreeSet<HostKey>,
    replies: BTreeMap<HostKey, UsageReply>,
    errors: BTreeMap<HostKey, Issue>,
    merged: MergedUsage,
}

impl Default for UsagePanel {
    fn default() -> Self {
        Self {
            tab: 0,
            range: 1,
            scroll: 0,
            request: None,
            discovering: true,
            pending: BTreeSet::new(),
            replies: BTreeMap::new(),
            errors: BTreeMap::new(),
            merged: MergedUsage::default(),
        }
    }
}

impl UsagePanel {
    pub(crate) fn request(&self) -> Option<Uuid> {
        self.request
    }

    pub(crate) fn take_query(&mut self) -> Option<(Uuid, UsageRange)> {
        if self.request.is_some() {
            return None;
        }
        let id = Uuid::new_v4();
        self.request = Some(id);
        self.discovering = true;
        self.pending = BTreeSet::from([HostKey::Local]);
        self.replies.clear();
        self.errors.clear();
        self.merged = MergedUsage::default();
        Some((id, RANGES[self.range]))
    }

    pub(crate) fn expect(&mut self, name: HostKey) {
        self.pending.insert(name);
    }

    pub(crate) fn discovered(&mut self, names: Vec<String>) {
        self.discovering = false;
        self.pending.extend(names.into_iter().map(HostKey::Remote));
    }

    pub(crate) fn answer(&mut self, name: HostKey, result: Result<UsageReply, Issue>, done: bool) {
        if done {
            self.pending.remove(&name);
        }
        match result {
            Ok(reply) => {
                self.errors.remove(&name);
                self.replies.insert(name, reply);
                let mut seen = BTreeSet::new();
                self.merged =
                    merge_usage(self.replies.values().filter(|r| r.host.is_empty() || seen.insert(&r.host)).cloned());
            }
            Err(e) => {
                self.errors.insert(name, e);
            }
        }
    }

    fn busy(&self) -> bool {
        self.discovering || !self.pending.is_empty()
    }

    /// True if the panel stays open.
    pub(crate) fn on_key(&mut self, k: KeyEvent) -> bool {
        if !k.modifiers.is_empty() && k.modifiers != KeyModifiers::SHIFT {
            return true;
        }
        let tab = match k.code {
            KeyCode::Esc => return false,
            KeyCode::Tab => Some((self.tab + 1) % TABS.len()),
            KeyCode::BackTab => Some((self.tab + TABS.len() - 1) % TABS.len()),
            KeyCode::Char('l') => Some(0),
            KeyCode::Char('c') => Some(1),
            KeyCode::Char('t') => Some(2),
            KeyCode::Char(n @ '1'..='4') => {
                let range = n as usize - '1' as usize;
                if range != self.range {
                    self.range = range;
                    self.scroll = 0;
                    self.request = None;
                }
                None
            }
            KeyCode::Char('r') => {
                self.request = None;
                None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1);
                None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                None
            }
            _ => None,
        };
        if let Some(tab) = tab {
            self.tab = tab;
            self.scroll = 0;
        }
        true
    }

    pub(crate) fn render(&mut self, width: usize, height: usize, now: i64) -> (Vec<Line>, (usize, usize)) {
        let mut tabs = vec![paint("Usage  ", Role::Strong)];
        tabs.extend(TABS.iter().enumerate().map(|(i, label)| choice(label, i == self.tab)));
        let ranges = RANGES
            .iter()
            .enumerate()
            .map(|(i, &r)| choice(&format!("{} {}", i + 1, view::range_label(r)), i == self.range))
            .collect();
        let mut frame = Frame { header: vec![tabs, ranges], footer: vec![] };
        if height >= 5 {
            frame.footer.push(vec![paint("l/c/t or Tab · ↑/↓ scroll · r refresh · Esc close", Role::Faint)]);
        }
        let mut body = Vec::new();
        if self.busy() {
            body.push(vec![paint("refreshing…", Role::Faint)]);
        }
        match self.tab {
            0 => self.limits(&mut body, now),
            1 => self.stats(&mut body, width, now, Metric::Cost),
            _ => self.stats(&mut body, width, now, Metric::Tokens),
        }
        let issues = self.errors.iter().map(|(key, issue)| {
            let host = self.replies.get(key).map(|reply| reply.host.as_str()).filter(|host| !host.is_empty());
            (host.unwrap_or_else(|| key.label()), issue)
        });
        let limits_errors = if self.tab == 0 { self.merged.limits_errors.as_slice() } else { &[] };
        body.extend(
            view::host_notes(issues, limits_errors).into_iter().map(|note| vec![paint(note.text, Role::Faint)]),
        );
        let count = frame.body_rows(height, 1);
        self.scroll = self.scroll.min(body.len().saturating_sub(count));
        let body = body.into_iter().skip(self.scroll).take(count).collect();
        (frame.finish(body, width).into_iter().take(height).collect(), (0, 0))
    }

    fn limits(&self, out: &mut Vec<Line>, now: i64) {
        let Some(snapshot) = &self.merged.limits else {
            if !self.busy() {
                out.push(vec![paint(view::NO_ACCOUNT_LIMITS, Role::Faint)]);
            }
            return;
        };
        out.push(vec![paint(view::age(snapshot.fetched_at, now), Role::Faint)]);
        if snapshot.accounts.is_empty() && !self.busy() {
            out.push(vec![paint(view::NO_ACCOUNT_LIMITS, Role::Faint)]);
        }
        for account in &snapshot.accounts {
            let heading = std::iter::once(account.provider.as_str())
                .chain(account.account_label.as_deref())
                .chain(account.plan.as_deref())
                .collect::<Vec<_>>()
                .join(" · ");
            let mut row = vec![paint(heading, Role::Strong)];
            if account.fetched_at < snapshot.fetched_at {
                row.push(paint(format!("  {}", view::age(account.fetched_at, now)), Role::Faint));
            }
            out.push(row);
            if account.limits.is_empty() {
                out.push(vec![paint("  No limits reported", Role::Faint)]);
            }
            for limit in &account.limits {
                let role = match view::severity(limit.used_fraction) {
                    Severity::Normal => Role::Accent,
                    Severity::Warn => Role::Warn,
                    Severity::Error => Role::Err,
                };
                let filled = (limit.used_fraction.unwrap_or(0.0).clamp(0.0, 1.0) * 10.0).round() as usize;
                let mut row = vec![
                    paint(format!("  {}", "█".repeat(filled)), role),
                    paint("░".repeat(10 - filled), Role::Faint),
                    paint(format!(" {:>4} ", view::percent(limit.used_fraction)), role),
                ];
                row.extend(plain(view::limit_label(limit, account.source)));
                if let Some(reset) = view::reset(limit.resets_at, now) {
                    row.push(paint(format!(" · {reset}"), Role::Faint));
                }
                out.push(row);
            }
        }
    }

    fn stats(&self, out: &mut Vec<Line>, width: usize, now: i64, metric: Metric) {
        let stats = &self.merged.stats;
        if self.replies.is_empty() {
            out.push(vec![paint("No usage data loaded", Role::Faint)]);
            return;
        }
        let totals = stats.totals;
        match metric {
            Metric::Cost => {
                out.push(vec![paint(
                    format!("{} total · {} replies", view::cost(totals.cost), totals.replies),
                    Role::Strong,
                )]);
                if let Some(note) = view::unpriced_note(totals.unpriced_replies) {
                    out.push(vec![paint(note, Role::Faint)]);
                }
            }
            Metric::Tokens => {
                let [input, output, cache_read, cache_write] = view::token_columns(totals);
                out.push(vec![paint(format!("{input} total input · {output} output"), Role::Strong)]);
                out.push(plain(format!(
                    "{cache_read} cache read · {cache_write} cache write · {} hit",
                    view::percent(totals.cache_hit_rate())
                )));
            }
        }
        let range = RANGES[self.range];
        let bucket = if range == UsageRange::Hours24 { "Per hour" } else { "Per day" };
        let series = view::series(stats, range, now, metric);
        out.push(vec![paint(bucket, Role::Faint)]);
        out.push(series_line(&series, width));
        if stats.models.is_empty() && stats.providers.is_empty() {
            out.push(vec![paint("No replies in this range", Role::Faint)]);
            return;
        }
        match metric {
            Metric::Cost => {
                let (providers, models) = view::cost_rows(stats);
                for (title, rows) in [("Provider", providers), ("Model", models)] {
                    out.push(table_row(title, "      Cost  Replies", width, Role::Faint));
                    for row in rows {
                        let cost =
                            if title == "Model" { view::model_cost(row.totals) } else { view::cost(row.totals.cost) };
                        out.push(table_row(
                            &row.label,
                            &format!("{cost:>10}  {:>7}", row.totals.replies),
                            width,
                            Role::Strong,
                        ));
                    }
                }
            }
            Metric::Tokens => {
                out.push(table_row("Model", "Total input    Output    Cache R    Cache W", width, Role::Faint));
                for row in view::token_rows(stats) {
                    let [i, o, r, w] = view::token_columns(row.totals);
                    out.push(table_row(&row.label, &format!("{i:>11} {o:>9} {r:>10} {w:>10}"), width, Role::Strong));
                }
            }
        }
    }
}

fn paint(text: impl Into<String>, role: Role) -> crate::text::line::Span {
    span(text, theme::get().fg(role))
}

fn choice(label: &str, active: bool) -> crate::text::line::Span {
    if active { paint(format!("[{label}] "), Role::Accent) } else { paint(format!(" {label}  "), Role::Faint) }
}

fn table_row(label: &str, values: &str, width: usize, role: Role) -> Line {
    let label_width = width.saturating_sub(values.chars().count() + 2).max(width / 3);
    let mut row = truncate(&vec![paint(label, role)], label_width);
    row.push(paint(format!("{}{values}", " ".repeat(label_width.saturating_sub(line_width(&row)) + 2)), role));
    row
}

fn series_line(series: &[f64], width: usize) -> Line {
    let n = series.len().min(width);
    let bars: Vec<_> =
        (0..n).map(|i| series[i * series.len() / n..(i + 1) * series.len() / n].iter().sum::<f64>()).collect();
    let peak = bars.iter().copied().fold(0.0, f64::max);
    let blocks = ['·', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let text = bars
        .into_iter()
        .map(|v| if v <= 0.0 { blocks[0] } else { blocks[((v / peak) * 8.0).ceil() as usize] })
        .collect::<String>();
    vec![paint(text, Role::Accent)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::line::line_text;
    use mu_front::host::usage::{
        AccountId, AccountKey, AccountLimits, LimitsSnapshot, LimitsSource, UsageBucket, UsageLimit, UsageModel,
        UsageStats, UsageTotals,
    };

    const NOW: i64 = 20 * 86_400_000;

    fn reply(host: &str, provider: &str, label: &str, plan: &str, fraction: f64, cost: f64) -> UsageReply {
        let totals = UsageTotals {
            cost,
            replies: 5,
            input: 500,
            output: 250,
            cache_read: 500,
            cache_write: 20,
            ..Default::default()
        };
        UsageReply {
            host: host.into(),
            limits_error: None,
            stats: UsageStats {
                totals,
                providers: BTreeMap::from([(provider.into(), totals)]),
                models: ["large", "small"]
                    .into_iter()
                    .map(|model| UsageModel {
                        provider: provider.into(),
                        model: model.into(),
                        totals: UsageTotals { cost: if model == "large" { cost * 0.8 } else { cost * 0.2 }, ..totals },
                    })
                    .collect(),
                buckets: vec![UsageBucket { start: NOW, totals }],
            },
            limits: Some(LimitsSnapshot {
                fetched_at: NOW - 180_000,
                accounts: vec![AccountLimits {
                    identity: Some(AccountKey { provider: provider.into(), id: AccountId::Account(label.into()) }),
                    source: LimitsSource::Gateway,
                    fetched_at: NOW - 180_000,
                    provider: provider.into(),
                    account_label: Some(label.into()),
                    plan: Some(plan.into()),
                    limits: vec![UsageLimit {
                        id: "primary".into(),
                        label: "Primary".into(),
                        window_id: Some("5h".into()),
                        window_label: None,
                        duration_ms: None,
                        resets_at: Some(NOW + 900_000),
                        tier: Some("priority".into()),
                        model_id: None,
                        shared: None,
                        shared_group: None,
                        used_fraction: Some(fraction),
                        status: None,
                    }],
                }],
            }),
        }
    }

    #[test]
    fn waits_for_discovery_and_each_final_reply_before_showing_empty_limits() {
        let mut p = UsagePanel::default();
        p.take_query().unwrap();
        p.expect(HostKey::Attached);
        p.answer(HostKey::Local, Err(Issue::Failed("Local host failed".into())), true);
        p.answer(HostKey::Attached, Err(Issue::Failed("Attached host failed".into())), true);
        assert!(p.busy());
        p.discovered(vec!["Attached host".into()]);
        let distant = HostKey::Remote("Attached host".into());
        let mut cached = reply("devbox", "anthropic", "alice", "Max", 0.50, 1.0);
        cached.limits.as_mut().unwrap().accounts.clear();
        cached.limits_error = Some("Cached limits may be stale".into());
        p.answer(distant.clone(), Ok(cached), false);
        let render = |p: &mut UsagePanel| p.render(100, 25, NOW).0.iter().map(line_text).collect::<Vec<_>>().join("\n");
        let still_busy = render(&mut p);
        assert!(still_busy.contains("refreshing…"));
        assert!(!still_busy.contains(view::NO_ACCOUNT_LIMITS));
        p.answer(distant, Err(Issue::Failed("Connection timed out".into())), true);
        let finished = render(&mut p);
        assert!(!finished.contains("refreshing…"));
        assert_eq!(finished.matches("devbox:").count(), 1);
        assert!(finished.contains("Cached limits may be stale · Connection timed out"));
        assert!(finished.find(view::NO_ACCOUNT_LIMITS).unwrap() < finished.find("devbox:").unwrap());
    }

    #[test]
    fn cost_tab_marks_fully_unpriced_models_and_qualifies_total() {
        let mut p = UsagePanel::default();
        let mut local = reply("local", "anthropic", "alice", "Max", 0.50, 1.0);
        local.stats.totals.unpriced_replies = 2;
        local.stats.models[1].totals = UsageTotals { replies: 2, unpriced_replies: 2, ..Default::default() };
        p.take_query().unwrap();
        p.discovered(vec![]);
        p.answer(HostKey::Local, Ok(local), true);
        p.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        let lines = p.render(96, 25, NOW).0.iter().map(line_text).collect::<Vec<_>>();
        assert!(lines.iter().any(|line| line.contains("Total excludes 2 unpriced replies.")));
        assert!(lines.iter().any(|line| line.contains("anthropic/small") && line.contains('—')));
        assert!(lines.iter().any(|line| line.contains("anthropic/large") && line.contains("$0.80")));
    }

    #[test]
    fn displays_cached_limits_then_merged_stats_and_a_remote_refusal() {
        let mut p = UsagePanel::default();
        assert_eq!(p.take_query().unwrap().1, UsageRange::Days7);
        p.discovered(vec!["far".into(), "legacy".into()]);
        let local = reply("local", "anthropic", "alice", "Max", 0.50, 1.0);
        p.answer(HostKey::Local, Ok(local.clone()), false);
        let render = |p: &mut UsagePanel| p.render(96, 25, NOW).0.iter().map(line_text).collect::<Vec<_>>().join("\n");
        let cached = render(&mut p);
        assert!(cached.contains("refreshing…") && cached.contains("alice · Max"), "{cached}");
        p.answer(
            HostKey::Remote("legacy".into()),
            Err(Issue::Unavailable(mu_front::host::usage::remote::NEEDS_AGENT_OR_REMOTE)),
            true,
        );
        p.answer(HostKey::Remote("far".into()), Ok(reply("far", "openai", "work", "Pro", 0.80, 2.0)), true);
        p.answer(HostKey::Local, Ok(local), true);
        let limits = render(&mut p);
        for text in [
            "50%",
            "80%",
            "priority",
            "work · Pro",
            "updated 3m ago",
            "resets in 15m",
            "legacy: Usage needs a running agent or a newer mu on the remote.",
        ] {
            assert!(limits.contains(text), "missing {text}: {limits}");
        }
        assert!(!limits.contains("refreshing…"));
        p.on_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        let cost = render(&mut p);
        assert!(cost.contains("$3.00 total · 10 replies") && cost.contains('█'), "{cost}");
        assert!(cost.find("openai/large").unwrap() < cost.find("anthropic/large").unwrap(), "{cost}");
        p.on_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        let tokens = render(&mut p);
        assert!(tokens.contains("2K total input · 500 output") && tokens.contains("49% hit"), "{tokens}");
        assert!(tokens.contains("Total input"), "{tokens}");
        for model in ["anthropic/small", "openai/small"] {
            let row = tokens.lines().find(|line| line.starts_with(model)).unwrap();
            assert_eq!(row.split_whitespace().collect::<Vec<_>>(), [model, "1K", "250", "500", "20"]);
        }
        p.on_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE));
        assert_eq!(p.take_query().unwrap().1, UsageRange::Days90);
        assert!(!render(&mut p).contains("openai/small"));
        assert!(!p.on_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)));
    }
}
