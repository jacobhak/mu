//! Native GPUI vector diagram view for Mermaid diagrams via `mu_base::diagram::VectorDiagram`.

use super::{card, mono, small, ui};
use crate::theme::{self, Theme, metrics};
use crate::zoom::{self, pt};
use gpui::prelude::*;
use gpui::{
    AnyElement, Bounds, FontStyle, FontWeight, Hsla, PathBuilder, Pixels, Point, Rgba as GpuiRgba, TextAlign, TextRun,
    Window, canvas, div, point, px,
};
use mu_base::diagram::{Diagram, PathCmd, Rgba, TextAnchor, TextBaseline, ThemeAppearance, VectorDiagram, VectorItem};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

const PAD: f32 = 8.0;
const MIN_H: f32 = 110.0;
const MAX_H: f32 = 460.0;
const MAX_SCALE: f32 = 1.35;
const CACHE_CAP: usize = 32;

type CacheEntry = (u64, bool, Arc<Result<VectorDiagram, String>>);

fn cache() -> &'static Mutex<VecDeque<CacheEntry>> {
    static CACHE: OnceLock<Mutex<VecDeque<CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(CACHE_CAP)))
}

fn render_cached(source: &str, dark: bool) -> Arc<Result<VectorDiagram, String>> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    let key = hasher.finish();
    {
        let guard = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, _, scene)) = guard.iter().find(|(k, d, _)| *k == key && *d == dark) {
            return Arc::clone(scene);
        }
    }
    let app = if dark { ThemeAppearance::Dark } else { ThemeAppearance::Light };
    let built = Arc::new(mu_base::diagram::render_vector(source, app));
    let mut guard = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.len() >= CACHE_CAP {
        guard.pop_front();
    }
    guard.push_back((key, dark, Arc::clone(&built)));
    built
}

fn to_hsla(c: Rgba) -> Hsla {
    GpuiRgba { r: c.r as f32 / 255.0, g: c.g as f32 / 255.0, b: c.b as f32 / 255.0, a: c.a }.into()
}

fn replay_commands(builder: &mut PathBuilder, commands: &[PathCmd], map: impl Fn([f32; 2]) -> Point<Pixels>) {
    for cmd in commands {
        match *cmd {
            PathCmd::MoveTo(p) => builder.move_to(map(p)),
            PathCmd::LineTo(p) => builder.line_to(map(p)),
            PathCmd::QuadTo(c, p) => builder.curve_to(map(p), map(c)),
            PathCmd::CubicTo(c1, c2, p) => builder.cubic_bezier_to(map(p), map(c1), map(c2)),
            PathCmd::Close => builder.close(),
        }
    }
}

fn paint_scene(scene: &VectorDiagram, b: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let z = zoom::factor(window);
    let pad = PAD * z;
    let avail_w = (f32::from(b.size.width) - 2.0 * pad).max(1.0);
    let avail_h = (f32::from(b.size.height) - 2.0 * pad).max(1.0);
    let scale = (avail_w / scene.width.max(1.0)).min(avail_h / scene.height.max(1.0)).min(MAX_SCALE * z);
    let draw_w = scene.width * scale;
    let draw_h = scene.height * scale;
    let ox = f32::from(b.origin.x) + (f32::from(b.size.width) - draw_w) * 0.5;
    let oy = f32::from(b.origin.y) + (f32::from(b.size.height) - draw_h) * 0.5;

    let map = |p: [f32; 2]| point(px(ox + p[0] * scale), px(oy + p[1] * scale));

    for item in &scene.items {
        match item {
            VectorItem::Path { commands, fill: fill_color, stroke } => {
                if let Some(c) = fill_color {
                    let mut builder = PathBuilder::fill();
                    replay_commands(&mut builder, commands, map);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, to_hsla(*c));
                    } else {
                        // Degenerate paths with fewer than two points have no fill geometry.
                    }
                }
                if let Some(s) = stroke {
                    let mut builder = PathBuilder::stroke(px((s.width * scale).max(1.0)));
                    if let Some([a, b]) = s.dash {
                        builder = builder.dash_array(&[px((a * scale).max(1.0)), px((b * scale).max(1.0))]);
                    }
                    replay_commands(&mut builder, commands, map);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, to_hsla(s.color));
                    } else {
                        // Degenerate paths with fewer than two points have no stroke geometry.
                    }
                }
            }
            VectorItem::Text { x, y, text, font_size, bold, italic, monospace, anchor, baseline, color } => {
                let mut font = gpui::font(if *monospace { theme::mono() } else { theme::sans() });
                if *bold {
                    font = font.bold();
                }
                if *italic {
                    font.style = FontStyle::Italic;
                }
                let run = TextRun {
                    len: text.len(),
                    font,
                    color: to_hsla(*color),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let size_px = px((*font_size * scale).max(1.0));
                let shaped = window.text_system().shape_line(text.clone().into(), size_px, &[run], None);
                let px_x = match anchor {
                    TextAnchor::Start => ox + x * scale,
                    TextAnchor::Middle => ox + x * scale - f32::from(shaped.width) * 0.5,
                    TextAnchor::End => ox + x * scale - f32::from(shaped.width),
                };
                let px_y = match baseline {
                    TextBaseline::Alphabetic => oy + y * scale - f32::from(shaped.ascent),
                    TextBaseline::Central | TextBaseline::Middle => {
                        oy + y * scale - f32::from(shaped.ascent + shaped.descent) * 0.5
                    }
                };
                let line_height = px(f32::from(shaped.ascent + shaped.descent).max(f32::from(size_px)));
                match shaped.paint(point(px(px_x), px(px_y)), line_height, TextAlign::Left, None, window, cx) {
                    Ok(()) => {}
                    Err(err) => drop(err),
                }
            }
        }
    }
}

fn scene_canvas(
    t: &Theme,
    scene: Arc<Result<VectorDiagram, String>>,
    title: Option<&str>,
    fallback_source: &str,
) -> AnyElement {
    let vec_scene = match scene.as_ref() {
        Ok(vec_scene) => vec_scene,
        Err(err) => {
            let mut c = card(t).flex().flex_col().gap(pt(metrics::STACK));
            if let Some(title) = title.filter(|s| !s.is_empty()) {
                c = c.child(ui(t).font_weight(FontWeight::SEMIBOLD).child(title.to_string()));
            }
            return c
                .child(small(t).text_color(t.tertiary).child(err.clone()))
                .child(
                    mono(t)
                        .p(pt(PAD))
                        .bg(t.well)
                        .border_1()
                        .border_color(t.border)
                        .rounded(pt(metrics::RADIUS))
                        .text_color(t.secondary)
                        .child(fallback_source.to_string()),
                )
                .into_any_element();
        }
    };
    let h = (vec_scene.height + 2.0 * PAD).clamp(MIN_H, MAX_H);
    let paint_ref = Arc::clone(&scene);
    let surface = canvas(
        |_, _, _| {},
        move |b, (), window, cx| {
            if let Ok(s) = paint_ref.as_ref() {
                paint_scene(s, b, window, cx);
            } else {
                // Unreachable: `scene_canvas` already returned the fallback card on `Err`.
            }
        },
    )
    .size_full();

    let box_el = div()
        .w_full()
        .min_w_0()
        .h(pt(h))
        .bg(t.well)
        .border_1()
        .border_color(t.border)
        .rounded(pt(metrics::RADIUS))
        .overflow_hidden()
        .child(surface);

    if let Some(title) = title.filter(|s| !s.is_empty()) {
        card(t)
            .flex()
            .flex_col()
            .gap(pt(metrics::STACK))
            .child(ui(t).font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
            .child(box_el)
            .into_any_element()
    } else {
        box_el.into_any_element()
    }
}

/// Reports whether `source` renders as a native vector diagram rather than falling back to a code card.
pub fn can_render(t: &Theme, source: &str) -> bool {
    render_cached(source, t.dark).is_ok()
}

/// Render a validated `Diagram` tool result natively in GPUI.
pub fn view(t: &Theme, d: &Diagram) -> AnyElement {
    let scene = render_cached(&d.source, t.dark);
    let title = d.title.as_deref().unwrap_or(&d.kind);
    scene_canvas(t, scene, Some(title), &d.source)
}

/// Render a fenced ` ```mermaid ` Markdown block natively in GPUI; `None` falls back to a code card.
pub fn inline(t: &Theme, source: &str) -> Option<AnyElement> {
    let scene = render_cached(source, t.dark);
    if scene.is_err() {
        return None;
    }
    Some(scene_canvas(t, scene, None, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, TestAppContext};
    use mu_base::diagram::parse;
    use serde_json::json;

    struct Host {
        theme: Theme,
        diagram: Diagram,
    }

    impl Render for Host {
        fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(pt(640.0)).p(pt(16.0)).bg(self.theme.window).child(view(&self.theme, &self.diagram))
        }
    }

    #[gpui::test]
    fn flowchart_and_sequence_paint_in_gpui(cx: &mut TestAppContext) {
        let samples = [
            json!({"title": "Architecture", "source": "flowchart LR\n  A[Client] -->|HTTP| B[Server]"}),
            json!({"title": "Handshake", "source": "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: Hi"}),
        ];
        for args in samples {
            let diagram = parse(&args).expect("valid diagram");
            let (_, vcx) = cx.add_window_view(|_, _| Host { theme: Theme::build(0), diagram });
            vcx.refresh().expect("diagram renders without panic");
        }
    }
}
