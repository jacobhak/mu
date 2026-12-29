//! Renders profile usage from a snapshot; the owning pane handles queries and selection.
use super::{
    Icon, SegSelect, button, card, chart, icon, key_hint_inline, meta, row, segmented_click_named, separator, small,
    text,
};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{Note, copy, note_line, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, Window, div, relative};
use mu_base::chart::{Chart, Kind, Series};
use mu_front::host::usage::view::{self as usage, HostNote, Metric, Severity};
use mu_front::host::usage::{AccountLimits, LimitsSource, MergedUsage, UsageLimit, UsageRange, UsageTotals};
use std::cmp::Reverse;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Limits,
    Cost,
    Tokens,
}

pub const TABS: [Tab; 3] = [Tab::Limits, Tab::Cost, Tab::Tokens];
pub const RANGES: [UsageRange; 4] = [UsageRange::Hours24, UsageRange::Days7, UsageRange::Days30, UsageRange::Days90];

impl Tab {
    pub fn index(self) -> usize {
        TABS.iter().position(|tab| *tab == self).expect("all usage tabs")
    }

    fn label(self) -> &'static str {
        match self {
            Self::Limits => "Limits",
            Self::Cost => "Cost",
            Self::Tokens => "Tokens",
        }
    }
}

pub struct Data<'a> {
    pub tab: Tab,
    pub range: UsageRange,
    pub merged: &'a MergedUsage,
    pub busy: bool,
    pub notes: &'a [HostNote],
    /// Unix milliseconds.
    pub now: i64,
    pub scope: &'a str,
    pub hints: bool,
}

pub type RefreshAction = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Actions {
    pub tab: SegSelect,
    pub range: SegSelect,
    pub refresh: RefreshAction,
}

pub fn render(t: &Theme, data: &Data<'_>, actions: Actions, scroll: &ScrollHandle) -> AnyElement {
    let selected_tab = data.tab.index();
    let selected_range = RANGES.iter().position(|range| *range == data.range).expect("all usage ranges");
    let tab_keys: &[&'static str] = &["L", "C", "T"];
    let range_keys: &[&'static str] = &["1", "2", "3", "4"];
    let on_refresh = actions.refresh;
    let refresh = press::tip(
        press::pressable_fill(
            "usage-refresh",
            // gate: allow(raw-button) lone refresh button in the usage toolbar
            button(t, "Refresh", false).gap(pt(metrics::GRID)).children(data.hints.then(|| key_hint_inline(t, "R"))),
            Some(t.border),
            press::KeyRoute::Nav("R"),
            move |_, window, cx| on_refresh(window, cx),
        )
        .debug_selector(|| "usage-refresh".into()),
        if data.hints { "Refresh  R" } else { "Refresh" },
    );
    let right = div()
        .flex()
        .items_center()
        .gap(pt(metrics::STACK))
        .children((data.tab != Tab::Limits).then(|| {
            segmented_click_named(
                t,
                "usage-range",
                &RANGES.map(usage::range_label),
                data.hints.then_some(range_keys),
                selected_range,
                |i| press::KeyRoute::Nav(range_keys[i]),
                actions.range,
            )
        }))
        .child(refresh);
    let bar = line()
        .flex_wrap()
        .px(pt(metrics::PAD_WIDE))
        .pb(pt(metrics::PAD))
        .child(segmented_click_named(
            t,
            "usage-tab",
            &TABS.map(Tab::label),
            data.hints.then_some(tab_keys),
            selected_tab,
            |i| press::KeyRoute::Nav(tab_keys[i]),
            actions.tab,
        ))
        .child(right);
    let body = match data.tab {
        Tab::Limits => limits(t, data),
        Tab::Cost => history(t, data, Metric::Cost),
        Tab::Tokens => history(t, data, Metric::Tokens),
    };
    div()
        .id("usage")
        .debug_selector(|| "usage".into())
        .size_full()
        .flex()
        .flex_col()
        .bg(t.window)
        .child(header(t, data.scope))
        .child(bar)
        .child(separator(t))
        .child(
            div()
                .id("usage-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(col().p(pt(metrics::PAD_WIDE)).children(notices(t, data)).child(body)),
        )
        .into_any_element()
}

fn col() -> Div {
    div().flex().flex_col().gap(pt(metrics::STACK))
}

fn line() -> Div {
    div().flex().items_center().justify_between().gap(pt(metrics::STACK))
}

fn heading(t: &Theme, title: impl Into<SharedString>) -> Div {
    text(t, ty::TITLE3).font_weight(ty::TITLE3.emphasized).child(title.into())
}

fn header(t: &Theme, scope: &str) -> Div {
    line()
        .px(pt(metrics::PAD_WIDE))
        .py(pt(metrics::PAD))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::STACK))
                .child(icon(Icon::Gauge, ty::HEADLINE, t.secondary))
                .child(heading(t, "Usage")),
        )
        .child(meta(t).text_right().min_w_0().child(scope.to_owned()))
}

fn notices(t: &Theme, data: &Data<'_>) -> Option<Div> {
    if !data.busy && data.notes.is_empty() {
        return None;
    }
    Some(
        col()
            .children(data.busy.then(|| {
                note_line(t, &Note::info("Refreshing usage…"))
                    .id("usage-refreshing")
                    .debug_selector(|| "usage-refreshing".into())
            }))
            .children(data.notes.iter().enumerate().map(|(i, note)| {
                let line = note_line(t, &Note::info(note.text.clone()));
                if data.tab == Tab::Limits {
                    let detail = mu_front::text::markdown::words(
                        &note.text,
                        None,
                        Default::default(),
                        mu_front::limits::LIMITS_TIP_COLUMNS,
                    )
                    .iter()
                    .map(|row| mu_front::style::line_text(row))
                    .collect::<Vec<_>>()
                    .join("\n");
                    press::truncated(press::item_id("limits-note", i), line, detail)
                        .debug_selector(move || format!("limits-note-{i}"))
                        .into_any_element()
                } else {
                    line.into_any_element()
                }
            }))
            .debug_selector(|| "usage-notices".into()),
    )
}

fn limits(t: &Theme, data: &Data<'_>) -> Div {
    let snapshot = data.merged.limits.as_ref();
    let updated = snapshot.map(|snapshot| copy::sentence(&usage::age(snapshot.fetched_at, data.now)).into_owned());
    let accounts = snapshot.map_or(&[][..], |snapshot| snapshot.accounts.as_slice());
    col()
        .debug_selector(|| "usage-limits".into())
        .child(line().child(heading(t, "Account limits")).children(updated.map(|age| small(t).child(age))))
        .children(accounts.iter().map(|account| account_card(t, account, data.now)))
        .children((accounts.is_empty() && !data.busy).then(|| meta(t).child(usage::NO_ACCOUNT_LIMITS)))
}

fn account_card(t: &Theme, account: &AccountLimits, now: i64) -> Div {
    let title = match &account.plan {
        Some(plan) => format!("{} · {plan}", account.provider),
        None => account.provider.clone(),
    };
    card(t)
        .p(pt(metrics::PAD))
        .gap(pt(metrics::STACK))
        .child(
            line().child(text(t, ty::HEADLINE).child(title)).children(
                account.account_label.as_ref().map(|label| small(t).text_right().min_w_0().child(label.clone())),
            ),
        )
        .children(account.limits.chunks(3).map(|windows| {
            div()
                .flex()
                .gap(pt(metrics::COLUMN))
                .children(windows.iter().map(|limit| quota(t, limit, account.source, now)))
        }))
        .children(account.limits.is_empty().then(|| small(t).child("No limits reported.")))
}

fn quota(t: &Theme, limit: &UsageLimit, source: LimitsSource, now: i64) -> Div {
    let fraction = limit.used_fraction.filter(|f| f.is_finite());
    let color = match usage::severity(fraction) {
        Severity::Normal => t.accent,
        Severity::Warn => t.warn,
        Severity::Error => t.err,
    };
    let used = if fraction.is_some() { format!("{} used", usage::percent(fraction)) } else { "Not reported".into() };
    let reset = usage::reset(limit.resets_at, now).map(|reset| copy::sentence(&reset).into_owned());
    col()
        .flex_1()
        .min_w_0()
        .gap(pt(metrics::GRID))
        .child(
            line()
                .flex_wrap()
                .child(small(t).text_color(t.label).child(usage::limit_label(limit, source)))
                .child(small(t).text_color(t.label).child(used)),
        )
        .child(
            div().h(pt(metrics::GRID)).bg(t.fill).rounded_full().overflow_hidden().children(
                fraction.map(|f| div().h_full().w(relative(f.clamp(0.0, 1.0) as f32)).bg(color).rounded_full()),
            ),
        )
        .children(reset.map(|reset| small(t).child(reset)))
        .children(limit.status.as_ref().map(|status| small(t).child(copy::sentence(status).into_owned())))
}

fn history(t: &Theme, data: &Data<'_>, metric: Metric) -> Div {
    let stats = &data.merged.stats;
    let (title, total, selector) = match metric {
        Metric::Cost => ("Estimated cost", format!("{} USD", usage::cost(stats.totals.cost)), "usage-cost"),
        Metric::Tokens => ("Total tokens", usage::tokens(stats.totals.total_tokens()), "usage-tokens"),
    };
    let section =
        col().debug_selector(move || selector.into()).child(line().child(heading(t, title)).child(heading(t, total)));
    if stats.totals.replies == 0 {
        let empty = if data.notes.is_empty() {
            "No usage recorded for this range."
        } else {
            "No usage available for this range."
        };
        return section.children((!data.busy).then(|| meta(t).child(empty)));
    }
    section
        .children(
            (metric == Metric::Cost)
                .then(|| usage::unpriced_note(stats.totals.unpriced_replies))
                .flatten()
                .map(|note| meta(t).child(note)),
        )
        .children(matches!(metric, Metric::Tokens).then(|| token_summary(t, stats.totals)))
        .child(trend(t, data, metric))
        .child(model_table(t, data, metric))
}

fn token_summary(t: &Theme, totals: UsageTotals) -> Div {
    let hit = usage::percent(totals.cache_hit_rate());
    let [input, output, cache_read, cache_write] = usage::token_columns(totals);
    line().flex_wrap().children(
        [
            ("Total input", input),
            ("Output", output),
            ("Cache read", cache_read),
            ("Cache write", cache_write),
            ("Cache hit rate", hit),
        ]
        .map(|(label, number)| small(t).child(format!("{label}: {number}"))),
    )
}

fn trend(t: &Theme, data: &Data<'_>, metric: Metric) -> AnyElement {
    let hourly = data.range == UsageRange::Hours24;
    let period = if hourly { "Hourly" } else { "Daily" };
    let (unit, scale) = match metric {
        Metric::Cost => ("cost (USD)", 1.0),
        Metric::Tokens => ("tokens (millions)", 1e6),
    };
    let span = if hourly { 3_600 } else { 86_400 };
    let values = usage::series(&data.merged.stats, data.range, data.now, metric);
    let first = data.now.div_euclid(span * 1_000) - (values.len() as i64 - 1);
    let points = values.into_iter().enumerate().map(|(i, v)| (((first + i as i64) * span) as f64, v / scale)).collect();
    chart::utc_time_view(
        t,
        &Chart {
            kind: Kind::Time,
            title: Some(format!("{period} {unit} · UTC")),
            series: vec![Series { name: String::new(), points }],
            bars: vec![],
            values: vec![],
            height: 9,
        },
        hourly,
    )
}

fn model_table(t: &Theme, data: &Data<'_>, metric: Metric) -> Div {
    let mut models: Vec<_> = data.merged.stats.models.iter().collect();
    match metric {
        Metric::Cost => models.sort_by(|a, b| b.totals.cost.total_cmp(&a.totals.cost)),
        Metric::Tokens => models.sort_by_key(|m| Reverse(m.totals.total_tokens())),
    }
    let table_row = |model: Div, provider: Div, numbers: Vec<Div>| {
        row(t, false, false)
            .child(model.flex_1().min_w_0())
            .child(provider.flex_1().min_w_0())
            .children(numbers.into_iter().map(|d| d.flex_1().min_w_0().text_right()))
    };
    let labels: &[&str] = match metric {
        Metric::Cost => &["Cost (USD)", "Replies"],
        Metric::Tokens => &["Total input", "Output", "Cache read", "Cache write"],
    };
    card(t)
        .p(pt(metrics::PAD))
        .debug_selector(|| "usage-by-model".into())
        .child(text(t, ty::HEADLINE).px(pt(metrics::GRID)).child("By model"))
        .child(table_row(
            small(t).child("Model"),
            small(t).child("Provider"),
            labels.iter().map(|&l| small(t).child(l)).collect(),
        ))
        .children(models.into_iter().flat_map(|m| {
            let u = m.totals;
            let numbers = match metric {
                Metric::Cost => {
                    vec![
                        small(t).text_color(t.label).child(usage::model_cost(u)),
                        small(t).child(u.replies.to_string()),
                    ]
                }
                Metric::Tokens => usage::token_columns(u).map(|n| small(t).text_color(t.label).child(n)).into(),
            };
            [
                separator(t),
                table_row(
                    small(t).text_color(t.label).child(m.model.clone()),
                    small(t).child(m.provider.clone()),
                    numbers,
                ),
            ]
        }))
}
