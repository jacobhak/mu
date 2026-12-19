//! Native GPUI chart view for `mu_base::chart::Chart` (`line`, `scatter`, `time`, `bar`, `spark`).
use super::{card, small, ui};
use crate::theme::{Theme, metrics, ty};
use crate::zoom::{self, pt};
use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, Corners, Hsla, PathBuilder, Pixels, Point, canvas, div, fill, point, px, relative, size,
};
use mu_base::chart::{Chart, Kind, Series};

/// Inner padding inside a plot canvas so boundary strokes and dots are not clipped.
const PLOT_PAD: f32 = 8.0;
/// Pixels per chart `height` row for XY plot areas.
const ROW_PX: f32 = 14.0;
/// Minimum and maximum plot height in pixels.
const MIN_PLOT_H: f32 = 80.0;
const MAX_PLOT_H: f32 = 420.0;
/// Width of the Y-axis tick label column.
const Y_AXIS_W: f32 = 52.0;
/// Diameter of scatter / sparse line point markers.
const DOT_SIZE: f32 = 5.0;
/// Sparkline canvas height.
const SPARK_H: f32 = 24.0;
/// Maximum number of points per series at which line charts also draw point dots.
const MAX_LINE_DOTS: usize = 24;

/// Series colours from the active theme, cycling for charts with more series.
fn series_color(t: &Theme, index: usize) -> Hsla {
    let palette = [t.accent, t.ok, t.warn, t.err, t.syn_keyword, t.syn_string];
    palette[index % palette.len()]
}

/// Finite `[min, max]` bounds, widened when flat or empty so division is always safe.
fn bounds(it: impl Iterator<Item = f64>) -> [f64; 2] {
    let (lo, hi) =
        it.filter(|v| v.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), v| (l.min(v), h.max(v)));
    match (lo.is_finite(), hi.is_finite()) {
        (true, true) if hi > lo => [lo, hi],
        (true, true) => [lo - 1.0, hi + 1.0],
        _ => [0.0, 1.0],
    }
}

/// `n` evenly spaced labels from `lo` to `hi`.
fn ticks(lo: f64, hi: f64, n: usize, fmt: impl Fn(f64) -> String) -> Vec<String> {
    let n = n.max(2);
    (0..n).map(|i| fmt(lo + (hi - lo) * i as f64 / (n - 1) as f64)).collect()
}

/// A number for an axis, bar value, or range: whole when large or integer, else up to 3 decimals.
pub(crate) fn format_num(v: f64) -> String {
    let a = v.abs();
    if a >= 100.0 || v == v.trunc() {
        format!("{v:.0}")
    } else {
        let places = if a >= 10.0 {
            1
        } else if a >= 1.0 {
            2
        } else {
            3
        };
        let s = format!("{v:.places$}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Format a unix-seconds timestamp in the local timezone, matching `mu-tui`.
pub(crate) fn format_time(secs: f64, span: f64) -> String {
    let pattern = if span < 86_400.0 { "%H:%M" } else { "%m-%d %H:%M" };
    jiff::Timestamp::from_second(secs.round() as i64)
        .map(|ts| ts.to_zoned(jiff::tz::TimeZone::system()).strftime(pattern).to_string())
        .unwrap_or_else(|_| format_num(secs))
}

fn map_point(b: Bounds<Pixels>, z: f32, x: f64, y: f64, xb: [f64; 2], yb: [f64; 2]) -> Point<Pixels> {
    let pad = PLOT_PAD * z;
    let inner_w = (f32::from(b.size.width) - pad * 2.0).max(1.0);
    let inner_h = (f32::from(b.size.height) - pad * 2.0).max(1.0);
    let tx = ((x - xb[0]) / (xb[1] - xb[0])).clamp(0.0, 1.0) as f32;
    let ty = ((y - yb[0]) / (yb[1] - yb[0])).clamp(0.0, 1.0) as f32;
    point(b.origin.x + px(pad + tx * inner_w), b.origin.y + px(pad + (1.0 - ty) * inner_h))
}

fn paint_dot(window: &mut gpui::Window, center: Point<Pixels>, color: Hsla) {
    let dot = DOT_SIZE * zoom::factor(window);
    let half = dot * 0.5;
    let rect = Bounds::new(point(center.x - px(half), center.y - px(half)), size(px(dot), px(dot)));
    let mut q = fill(rect, color);
    q.corner_radii = Corners::all(px(half));
    window.paint_quad(q);
}

fn paint_grid(window: &mut gpui::Window, b: Bounds<Pixels>, color: Hsla) {
    let pad = PLOT_PAD * zoom::factor(window);
    let inner_w = (f32::from(b.size.width) - pad * 2.0).max(0.0);
    let inner_h = (f32::from(b.size.height) - pad * 2.0).max(0.0);
    for frac in [0.0_f32, 0.5, 1.0] {
        let y = b.origin.y + px(pad + frac * inner_h);
        window.paint_quad(fill(Bounds::new(point(b.origin.x + px(pad), y), size(px(inner_w), px(1.0))), color));
    }
}

fn chart_header(t: &Theme, title: Option<&str>, series: &[Series]) -> Option<gpui::Div> {
    let show_legend = series.len() > 1 || series.iter().any(|s| !s.name.is_empty());
    if title.is_none() && !show_legend {
        return None;
    }
    let mut head = div().flex().flex_wrap().items_center().justify_between().gap(pt(metrics::STACK));
    if let Some(title) = title {
        head = head.child(ui(t).font_weight(ty::BODY.emphasized).child(title.to_string()));
    }
    if show_legend {
        let mut legend = div().flex().flex_wrap().items_center().gap(pt(metrics::STACK));
        for (i, s) in series.iter().enumerate() {
            legend = legend.child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(4.0))
                    .child(div().size(pt(8.0)).rounded_full().bg(series_color(t, i)))
                    .child(small(t).text_color(t.secondary).child(s.name.clone())),
            );
        }
        head = head.child(legend);
    }
    Some(head)
}

fn xy_view(t: &Theme, c: &Chart, utc_pattern: Option<&str>) -> AnyElement {
    let xb = bounds(c.series.iter().flat_map(|s| s.points.iter().map(|p| p.0)));
    let yb = bounds(c.series.iter().flat_map(|s| s.points.iter().map(|p| p.1)));
    let plot_h = (c.height as f32 * ROW_PX).clamp(MIN_PLOT_H, MAX_PLOT_H);

    // Y-axis ticks from top (max) to bottom (min).
    let y_labels: Vec<String> = ticks(yb[0], yb[1], 3, format_num).into_iter().rev().collect();
    let x_labels: Vec<String> = match c.kind {
        Kind::Time => {
            let span = xb[1] - xb[0];
            ticks(xb[0], xb[1], 3, |v| match utc_pattern {
                Some(pattern) => jiff::Timestamp::from_second(v.round() as i64)
                    .map(|ts| ts.to_zoned(jiff::tz::TimeZone::UTC).strftime(pattern).to_string())
                    .unwrap_or_else(|_| format_num(v)),
                None => format_time(v, span),
            })
        }
        _ => ticks(xb[0], xb[1], 5, format_num),
    };

    let series_data: Vec<(Hsla, Vec<(f64, f64)>)> =
        c.series.iter().enumerate().map(|(i, s)| (series_color(t, i), s.points.clone())).collect();
    let grid_color = t.separator;
    let kind = c.kind;

    let plot = canvas(
        |_, _, _| {},
        move |b, (), window, _cx| {
            let z = zoom::factor(window);
            paint_grid(window, b, grid_color);
            for (color, pts) in &series_data {
                if pts.is_empty() {
                    continue;
                }
                match kind {
                    Kind::Scatter => {
                        for &(x, y) in pts {
                            paint_dot(window, map_point(b, z, x, y, xb, yb), *color);
                        }
                    }
                    Kind::Line | Kind::Time => {
                        if pts.len() >= 2 {
                            let mut builder = PathBuilder::stroke(px(1.75 * z));
                            builder.move_to(map_point(b, z, pts[0].0, pts[0].1, xb, yb));
                            for &(x, y) in &pts[1..] {
                                builder.line_to(map_point(b, z, x, y, xb, yb));
                            }
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, *color);
                            } else {
                                paint_dot(window, map_point(b, z, pts[0].0, pts[0].1, xb, yb), *color);
                            }
                        }
                        if pts.len() <= MAX_LINE_DOTS {
                            for &(x, y) in pts {
                                paint_dot(window, map_point(b, z, x, y, xb, yb), *color);
                            }
                        }
                    }
                    Kind::Bar | Kind::Spark => {}
                }
            }
        },
    )
    .size_full();

    let mut y_col = div()
        .w(pt(Y_AXIS_W))
        .flex_none()
        .h(pt(plot_h))
        .flex()
        .flex_col()
        .justify_between()
        .items_end()
        .pr(pt(metrics::GRID));
    for label in y_labels {
        y_col = y_col.child(small(t).text_color(t.tertiary).child(label));
    }

    let plot_box = div()
        .flex_1()
        .min_w_0()
        .h(pt(plot_h))
        .bg(t.well)
        .border_1()
        .border_color(t.border)
        .rounded(pt(metrics::RADIUS))
        .overflow_hidden()
        .child(plot);

    let mut x_row = div().pl(pt(Y_AXIS_W)).flex().items_center().justify_between();
    for label in x_labels {
        x_row = x_row.child(small(t).text_color(t.tertiary).child(label));
    }

    let mut box_col = card(t).w_full().min_w_0().p(pt(metrics::PAD)).flex().flex_col().gap(pt(metrics::STACK));
    if let Some(header) = chart_header(t, c.title.as_deref(), &c.series) {
        box_col = box_col.child(header);
    }
    box_col.child(div().flex().items_stretch().min_w_0().child(y_col).child(plot_box)).child(x_row).into_any_element()
}

fn bar_view(t: &Theme, c: &Chart) -> AnyElement {
    let max = c.bars.iter().map(|b| b.1).fold(0.0_f64, f64::max);
    let mut box_col = card(t).w_full().min_w_0().p(pt(metrics::PAD)).flex().flex_col().gap(pt(metrics::STACK));
    if let Some(title) = &c.title {
        box_col = box_col.child(ui(t).font_weight(ty::BODY.emphasized).child(title.clone()));
    }
    let mut rows = div().flex().flex_col().gap(pt(metrics::GRID));
    for (i, (label, v)) in c.bars.iter().enumerate() {
        let frac = if max > 0.0 { (*v / max).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let color = series_color(t, i);
        let fill_bar = div().h_full().w(relative(frac)).when(*v > 0.0, |d| d.min_w(pt(2.0))).rounded(pt(3.0)).bg(color);
        let track = div().flex_1().min_w_0().h(pt(14.0)).rounded(pt(3.0)).bg(t.well).overflow_hidden().child(fill_bar);
        let row = div()
            .flex()
            .items_center()
            .gap(pt(metrics::STACK))
            .min_w_0()
            .child(
                div()
                    .w(pt(110.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(small(t).text_color(t.secondary).child(label.clone())),
            )
            .child(track)
            .child(
                div()
                    .min_w(pt(44.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(small(t).text_color(t.label).child(format_num(*v))),
            );
        rows = rows.child(row);
    }
    box_col.child(rows).into_any_element()
}

fn spark_view(t: &Theme, c: &Chart) -> AnyElement {
    let lo = c.values.iter().copied().filter(|v| v.is_finite()).fold(f64::INFINITY, f64::min);
    let hi = c.values.iter().copied().filter(|v| v.is_finite()).fold(f64::NEG_INFINITY, f64::max);
    let range_text = if lo.is_finite() && hi.is_finite() {
        format!("{}‥{}", format_num(lo), format_num(hi))
    } else {
        String::new()
    };
    let yb = bounds(c.values.iter().copied());
    let values = c.values.clone();
    let color = t.accent;

    let spark_canvas = canvas(
        |_, _, _| {},
        move |b, (), window, _cx| {
            if values.is_empty() {
                return;
            }
            let z = zoom::factor(window);
            let xb = [0.0, (values.len().saturating_sub(1)).max(1) as f64];
            if values.len() == 1 {
                paint_dot(window, map_point(b, z, 0.5, values[0], [0.0, 1.0], yb), color);
                return;
            }
            let mut builder = PathBuilder::stroke(px(1.5 * z));
            builder.move_to(map_point(b, z, 0.0, values[0], xb, yb));
            for (i, &v) in values.iter().enumerate().skip(1) {
                builder.line_to(map_point(b, z, i as f64, v, xb, yb));
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            } else {
                paint_dot(window, map_point(b, z, 0.0, values[0], xb, yb), color);
            }
        },
    )
    .flex_1()
    .min_w(pt(64.0))
    .h(pt(SPARK_H));

    let mut row =
        card(t).w_full().min_w_0().px(pt(metrics::PAD)).py(pt(8.0)).flex().items_center().gap(pt(metrics::STACK));
    if let Some(title) = &c.title {
        row = row.child(
            small(t).font_weight(ty::SUBHEADLINE.emphasized).text_color(t.label).flex_none().child(title.clone()),
        );
    }
    row.child(spark_canvas)
        .when(!range_text.is_empty(), |d| d.child(small(t).text_color(t.tertiary).flex_none().child(range_text)))
        .into_any_element()
}

/// Render a validated `Chart` natively in GPUI.
pub fn view(t: &Theme, c: &Chart) -> AnyElement {
    match c.kind {
        Kind::Line | Kind::Scatter | Kind::Time => xy_view(t, c, None),
        Kind::Bar => bar_view(t, c),
        Kind::Spark => spark_view(t, c),
    }
}

/// Render UTC bucket timestamps, with dates for daily buckets and 24-hour times for hourly buckets.
pub(super) fn utc_time_view(t: &Theme, c: &Chart, hourly: bool) -> AnyElement {
    xy_view(t, c, Some(if hourly { "%H:%M" } else { "%m-%d" }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window};
    use mu_base::chart::parse;
    use serde_json::json;

    struct Host {
        theme: Theme,
        chart: Chart,
    }

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(pt(600.0)).p(pt(16.0)).bg(self.theme.window).child(view(&self.theme, &self.chart))
        }
    }

    #[test]
    fn bounds_handles_flat_and_empty() {
        assert_eq!(bounds([1.0, 5.0].into_iter()), [1.0, 5.0]);
        assert_eq!(bounds([3.0, 3.0].into_iter()), [2.0, 4.0]);
        assert_eq!(bounds(std::iter::empty()), [0.0, 1.0]);
    }

    #[test]
    fn format_num_matches_axis_rules() {
        assert_eq!(format_num(120.0), "120");
        assert_eq!(format_num(12.5), "12.5");
        assert_eq!(format_num(1.25), "1.25");
        assert_eq!(format_num(0.125), "0.125");
        assert_eq!(format_num(4.0), "4");
    }

    #[test]
    fn format_time_switches_pattern_by_span() {
        let short = format_time(1_735_689_600.0, 3_600.0);
        let long = format_time(1_735_689_600.0, 200_000.0);
        assert!(short.contains(':'), "{short}");
        assert!(!short.contains('-'), "{short}");
        assert!(long.contains('-') && long.contains(':'), "{long}");
    }

    /// A painted solid quad: its colour, centre and size in points.
    #[derive(PartialEq)]
    struct Quad {
        color: Hsla,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    }

    fn painted(cx: &mut TestAppContext, args: serde_json::Value) -> Vec<Quad> {
        let chart = parse(&args).expect("valid chart");
        let (_, vcx) = cx.add_window_view(|_, _| Host { theme: Theme::build(0), chart });
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let scale = window.scale_factor();
            let quad = |color, b: Bounds<gpui::ScaledPixels>| {
                let (w, h) = (b.size.width.0 / scale, b.size.height.0 / scale);
                Quad { color, x: b.origin.x.0 / scale + w / 2.0, y: b.origin.y.0 / scale + h / 2.0, w, h }
            };
            // GPUI paints a rounded shape in strips with the same bounds but different masks.
            let mut shapes = Vec::new();
            for q in window.painted_quads() {
                if let Some(color) = q.background.as_solid() {
                    let shape = quad(color, q.bounds);
                    if !shapes.contains(&shape) {
                        shapes.push(shape);
                    }
                }
            }
            shapes
        })
    }

    /// The centres of the `size`-point square quads of series `index`, left to right: its dots at `DOT_SIZE`, its
    /// legend mark at 8.
    fn marks(quads: &[Quad], index: usize, size: f32) -> Vec<(f32, f32)> {
        let color = series_color(&Theme::build(0), index);
        let square = |q: &&Quad| q.color == color && (q.w - size).abs() < 0.6 && (q.h - size).abs() < 0.6;
        let mut at: Vec<(f32, f32)> = quads.iter().filter(square).map(|q| (q.x, q.y)).collect();
        at.sort_by(|a, b| a.0.total_cmp(&b.0));
        at
    }

    /// Lines are paths, which the test window does not report: what is checked is the dots, legend marks and bars.
    #[gpui::test]
    fn every_chart_kind_paints_its_data(cx: &mut TestAppContext) {
        let line = painted(
            cx,
            json!({"kind": "line", "title": "Throughput", "series": [
                {"name": "read", "points": [[0, 1], [1, 3], [2, 2]]},
                {"name": "write", "points": [[0, 2], [1, 1], [2, 4]]}
            ]}),
        );
        let (read, write) = (marks(&line, 0, DOT_SIZE), marks(&line, 1, DOT_SIZE));
        assert_eq!((read.len(), write.len()), (3, 3));
        assert!(read[1].1 < read[2].1 && read[2].1 < read[0].1, "a larger value is higher: {read:?}");
        assert!(write[2].1 < write[0].1 && write[0].1 < write[1].1, "a larger value is higher: {write:?}");
        assert_eq!(read[2].1, write[0].1, "both series draw 2 at the same height");
        assert_eq!((marks(&line, 0, 8.0).len(), marks(&line, 1, 8.0).len()), (1, 1), "the legend");

        let scatter = painted(
            cx,
            json!({"kind": "scatter", "height": 8, "series": [
                {"name": "samples", "points": [[0, 1], [1, 1], [2, 3]]}
            ]}),
        );
        let dots = marks(&scatter, 0, DOT_SIZE);
        assert_eq!(dots.len(), 3);
        assert!(dots[0].0 < dots[1].0 && dots[1].0 < dots[2].0, "{dots:?}");
        assert!((dots[0].1 - dots[1].1).abs() < 0.6 && dots[2].1 < dots[1].1, "{dots:?}");

        let time = painted(
            cx,
            json!({"kind": "time", "title": "Latency", "series": [
                {"name": "p95", "points": [["2025-01-01T00:00:00Z", 12], ["2025-01-02T00:00:00Z", 18]]}
            ]}),
        );
        let dots = marks(&time, 0, DOT_SIZE);
        assert_eq!(dots.len(), 2);
        assert!(dots[0].0 < dots[1].0 && dots[1].1 < dots[0].1, "{dots:?}");

        let bar = painted(
            cx,
            json!({"kind": "bar", "title": "Crates", "bars": [
                {"label": "mu-gui", "value": 42},
                {"label": "mu-tui", "value": 31},
                {"label": "zero", "value": 0}
            ]}),
        );
        let widths = |index| {
            let color = series_color(&Theme::build(0), index);
            let fills = bar.iter().filter(|q| q.color == color && q.w > 0.0 && q.h > 0.0);
            fills.map(|q| q.w).collect::<Vec<_>>()
        };
        let (gui, tui) = (widths(0), widths(1));
        assert_eq!((gui.len(), tui.len()), (1, 1));
        assert!((tui[0] / gui[0] - 31.0 / 42.0).abs() < 0.02, "bars are to scale: {tui:?} {gui:?}");
        assert!(widths(2).is_empty(), "a zero has no bar");

        let one = [json!({"kind": "spark", "values": [7]}), json!({"kind": "line", "series": [{"points": [[5, 5]]}]})];
        for args in one {
            assert_eq!(marks(&painted(cx, args), 0, DOT_SIZE).len(), 1, "one value is a dot");
        }
        let spark = painted(cx, json!({"kind": "spark", "title": "CPU", "values": [1, 5, 2, 8, 3]}));
        assert!(marks(&spark, 0, DOT_SIZE).is_empty(), "several values are a line, not dots");
    }
}
