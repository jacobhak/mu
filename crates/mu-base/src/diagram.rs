//! The `diagram` tool's data and Mermaid rendering helpers: argument validation, terminal Unicode
//! rendering, and (behind `diagram-draw`) flattened vector scenes for graphical clients.

use crate::message::json_len;
use merman::ascii::{AsciiLayoutProfile, AsciiRenderOptions, AsciiViewportPolicy, OverflowPolicy};
use merman::{AsciiRequest, OperationControl, ParseOptions, RenderOutput, RenderRequest, Renderer};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The full serialized argument envelope must fit in catch-up snapshots.
pub(crate) const MAX_ARGUMENT_BYTES: usize = 512 << 10;
/// Maximum UTF-8 byte length of Mermaid source accepted by the tool or renderer.
pub const MAX_SOURCE_BYTES: usize = 64 << 10;
/// Maximum characters in an optional diagram title.
pub const MAX_TITLE_CHARS: usize = 160;

#[derive(Deserialize)]
pub struct Args {
    source: String,
    title: Option<String>,
}

/// A validated Mermaid diagram.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagram {
    pub title: Option<String>,
    pub kind: String,
    pub source: String,
}

/// Checks Mermaid syntax and returns its canonical diagram family name (e.g. `"flowchart"`).
pub fn validate(source: &str) -> Result<String, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err("diagram `source` must not be empty".into());
    }
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!("diagram `source` is {} bytes; maximum is {MAX_SOURCE_BYTES}", source.len()));
    }
    let renderer = Renderer::new().with_parse_options(ParseOptions::strict());
    let parsed = renderer
        .parse_semantic(source, OperationControl::new())
        .map_err(|e| format!("invalid Mermaid diagram: {e}"))?
        .ok_or_else(|| "no Mermaid diagram detected".to_string())?;
    Ok(canonical_kind(parsed.diagram_type()).to_string())
}

fn canonical_kind(raw: &str) -> &str {
    match raw {
        "flowchart-v2" | "flowchart-elk" | "flowchart" => "flowchart",
        "sequence" | "sequenceDiagram" => "sequence",
        "state" | "stateDiagram" | "stateDiagram-v2" => "state",
        "class" | "classDiagram" | "classDiagram-v2" => "class",
        "er" | "erDiagram" => "er",
        other => other,
    }
}

/// Checks the arguments and resolves them into a validated diagram; an error names what to fix.
pub fn resolve(a: Args) -> Result<Diagram, String> {
    let source = a.source.trim().to_string();
    let kind = validate(&source)?;
    let title = a
        .title
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty())
        .map(|t| t.chars().take(MAX_TITLE_CHARS).collect::<String>());
    Ok(Diagram { title, kind, source })
}

/// Validates and resolves raw tool arguments.
pub fn parse(v: &Value) -> Result<Diagram, String> {
    if json_len(v) > MAX_ARGUMENT_BYTES {
        return Err(format!("diagram arguments exceed {MAX_ARGUMENT_BYTES} JSON bytes"));
    }
    let args: Args = serde_json::from_value(v.clone()).map_err(|e| format!("Invalid arguments for diagram: {e}"))?;
    resolve(args)
}

impl Diagram {
    /// What the model is told: that the user saw the diagram and its type.
    pub fn summary(&self) -> String {
        let title = self.title.as_deref().map(|t| format!(" \"{t}\"")).unwrap_or_default();
        format!("Diagram{title} shown to the user ({}). They see it as drawn; do not repeat the source.", self.kind)
    }
}

/// Renders a Mermaid diagram as Unicode box-drawing text fitted to `max_width` terminal columns.
pub fn render_unicode(source: &str, max_width: usize) -> Result<String, String> {
    if max_width < 20 {
        return Err("terminal width too narrow for diagram".into());
    }
    let source = source.trim();
    if source.is_empty() {
        return Err("diagram source is empty".into());
    }
    if source.len() > MAX_SOURCE_BYTES {
        return Err(format!("diagram source exceeds {MAX_SOURCE_BYTES} bytes"));
    }
    let renderer = Renderer::new().with_parse_options(ParseOptions::strict());
    let options = AsciiRenderOptions::unicode().with_layout_profile(AsciiLayoutProfile::Auto);
    let viewport = AsciiViewportPolicy::with_max_width(max_width).overflow(OverflowPolicy::Fallback);
    let output = renderer
        .render(RenderRequest::ascii(
            source,
            OperationControl::new(),
            AsciiRequest { options, viewport, ..Default::default() },
        ))
        .map_err(|e| e.to_string())?;
    let RenderOutput::Ascii(Some(report)) = output else {
        return Err("no Mermaid diagram detected".into());
    };
    let text = report.text.trim_end_matches('\n').to_string();
    if text.trim().is_empty() {
        return Err("diagram rendered empty output".into());
    }
    Ok(text)
}

#[cfg(feature = "diagram-draw")]
mod vector {
    use super::MAX_SOURCE_BYTES;
    use merman::draw_list::{
        DrawColor, DrawFontFamily, DrawFontStyle, DrawGenericFontFamily, DrawGroupTransform, DrawItem, DrawListOptions,
        DrawPaint, DrawPath, DrawPathCommand, DrawTextAnchor, DrawTextBaseline, DrawTextStyle,
    };
    use merman::theme::{Appearance, BuiltinPreset};
    use merman::{MermaidConfig, OperationControl, ParseOptions, Renderer};
    use std::f64::consts::PI;

    /// Light or dark palette selection for vector diagram rendering.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ThemeAppearance {
        Light,
        Dark,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Rgba {
        pub r: u8,
        pub g: u8,
        pub b: u8,
        pub a: f32,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Stroke {
        pub color: Rgba,
        pub width: f32,
        pub dash: Option<[f32; 2]>,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum PathCmd {
        MoveTo([f32; 2]),
        LineTo([f32; 2]),
        QuadTo([f32; 2], [f32; 2]),
        CubicTo([f32; 2], [f32; 2], [f32; 2]),
        Close,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum TextAnchor {
        Start,
        Middle,
        End,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum TextBaseline {
        Alphabetic,
        Central,
        Middle,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub enum VectorItem {
        Path {
            commands: Vec<PathCmd>,
            fill: Option<Rgba>,
            stroke: Option<Stroke>,
        },
        Text {
            x: f32,
            y: f32,
            text: String,
            font_size: f32,
            bold: bool,
            italic: bool,
            monospace: bool,
            anchor: TextAnchor,
            baseline: TextBaseline,
            color: Rgba,
        },
    }

    /// Renderer-neutral flattened vector drawing in Y-down coordinates starting at `(0, 0)`.
    #[derive(Clone, Debug, PartialEq)]
    pub struct VectorDiagram {
        pub width: f32,
        pub height: f32,
        pub items: Vec<VectorItem>,
    }

    #[derive(Clone, Copy)]
    struct Transform {
        ox: f64,
        oy: f64,
        affine: Option<DrawGroupTransform>,
        opacity: f32,
    }

    impl Transform {
        fn point(&self, p: [f64; 2]) -> [f32; 2] {
            let [x, y] = match self.affine {
                Some(t) => [
                    t.columns[0][0] * p[0] + t.columns[1][0] * p[1] + t.translation[0],
                    t.columns[0][1] * p[0] + t.columns[1][1] * p[1] + t.translation[1],
                ],
                None => p,
            };
            [(x - self.ox) as f32, (y - self.oy) as f32]
        }

        fn scale(&self) -> f32 {
            match self.affine {
                Some(t) => {
                    let sx = t.columns[0][0].hypot(t.columns[0][1]);
                    let sy = t.columns[1][0].hypot(t.columns[1][1]);
                    let avg = 0.5 * (sx + sy);
                    if avg.is_finite() && avg > 0.0 { avg as f32 } else { 1.0 }
                }
                None => 1.0,
            }
        }

        fn color(&self, c: DrawColor) -> Rgba {
            Rgba {
                r: c.red.round().clamp(0.0, 255.0) as u8,
                g: c.green.round().clamp(0.0, 255.0) as u8,
                b: c.blue.round().clamp(0.0, 255.0) as u8,
                a: (c.alpha as f32 * self.opacity).clamp(0.0, 1.0),
            }
        }
    }

    /// Renders a Mermaid diagram into a flattened vector scene with expanded markers and baked transforms.
    pub fn render_vector(source: &str, appearance: ThemeAppearance) -> Result<VectorDiagram, String> {
        let source = source.trim();
        if source.is_empty() {
            return Err("diagram source is empty".into());
        }
        if source.len() > MAX_SOURCE_BYTES {
            return Err(format!("diagram source exceeds {MAX_SOURCE_BYTES} bytes"));
        }
        let (app, mermaid_theme) = match appearance {
            ThemeAppearance::Light => (Appearance::Light, "default"),
            ThemeAppearance::Dark => (Appearance::Dark, "dark"),
        };
        let site_cfg = MermaidConfig::from_value(serde_json::json!({
            "look": "classic",
            "theme": mermaid_theme,
            "htmlLabels": false,
            "flowchart": { "htmlLabels": false }
        }));
        let plain = Renderer::builder()
            .with_site_config(site_cfg.clone())
            .build()
            .map_err(|e| e.to_string())?
            .with_parse_options(ParseOptions::strict());
        let req = plain.default_draw_list_request().with_options(DrawListOptions { expand_markers: true });
        let draw_list = match plain.render_draw_list_with(source, req, OperationControl::new()) {
            Ok(dl) => dl,
            Err(_) => {
                let themed = Renderer::builder()
                    .with_site_config(site_cfg)
                    .with_theme_preset(BuiltinPreset::Monograph, Some(app))
                    .build()
                    .map_err(|e| e.to_string())?
                    .with_parse_options(ParseOptions::strict());
                let req = themed.default_draw_list_request().with_options(DrawListOptions { expand_markers: true });
                themed.render_draw_list_with(source, req, OperationControl::new()).map_err(|e| e.to_string())?
            }
        };

        let vp = draw_list.viewport();
        let ox = vp.view_box.x;
        let oy = vp.view_box.y;
        let width = (vp.view_box.width.max(vp.width).max(1.0)) as f32;
        let height = (vp.view_box.height.max(vp.height).max(1.0)) as f32;

        let mut items = Vec::new();
        for group in draw_list.groups() {
            let tf = Transform {
                ox,
                oy,
                affine: group.effects.and_then(|e| e.transform),
                opacity: group.effects.and_then(|e| e.opacity).map_or(1.0, |o| (o as f32).clamp(0.0, 1.0)),
            };
            for item in &group.items {
                push_item(item, tf, &mut items);
            }
        }
        Ok(VectorDiagram { width, height, items })
    }

    fn convert_paint(paint: &DrawPaint, tf: Transform) -> (Option<Rgba>, Option<Stroke>) {
        let fill = paint.fill.map(|c| tf.color(c)).filter(|c| c.a > 0.0);
        let stroke = paint.stroke.and_then(|s| {
            let color = tf.color(s.color);
            let width = (s.width as f32) * tf.scale();
            if color.a <= 0.0 || width <= 0.0 {
                return None;
            }
            let dash = s.dash.map(|[a, b]| [(a as f32) * tf.scale(), (b as f32) * tf.scale()]);
            Some(Stroke { color, width, dash })
        });
        (fill, stroke)
    }

    fn push_path(commands: Vec<PathCmd>, paint: &DrawPaint, tf: Transform, out: &mut Vec<VectorItem>) {
        if commands.is_empty() {
            return;
        }
        let (fill, stroke) = convert_paint(paint, tf);
        if fill.is_none() && stroke.is_none() {
            return;
        }
        out.push(VectorItem::Path { commands, fill, stroke });
    }

    fn push_item(item: &DrawItem, tf: Transform, out: &mut Vec<VectorItem>) {
        match item {
            DrawItem::Rect { bounds, radius, paint } => {
                let cmds = rect_commands(bounds.x, bounds.y, bounds.width, bounds.height, *radius, tf);
                push_path(cmds, paint, tf, out);
            }
            DrawItem::Circle { center, radius, paint } => {
                let cmds = ellipse_commands(center[0], center[1], *radius, *radius, tf);
                push_path(cmds, paint, tf, out);
            }
            DrawItem::Ellipse { center, radii, paint } => {
                let cmds = ellipse_commands(center[0], center[1], radii[0], radii[1], tf);
                push_path(cmds, paint, tf, out);
            }
            DrawItem::Polygon { points, paint } => {
                if let Some((first, rest)) = points.split_first() {
                    let mut cmds = Vec::with_capacity(points.len() + 1);
                    cmds.push(PathCmd::MoveTo(tf.point(*first)));
                    for p in rest {
                        cmds.push(PathCmd::LineTo(tf.point(*p)));
                    }
                    cmds.push(PathCmd::Close);
                    push_path(cmds, paint, tf, out);
                }
            }
            DrawItem::Path(path) | DrawItem::WindowedPath { path, .. } => {
                push_draw_path(path, tf, out);
            }
            DrawItem::Text(t) => {
                if !t.text.is_empty() {
                    push_text([t.position[0], t.position[1] + t.dy], &t.text, t.anchor, t.baseline, &t.style, tf, out);
                }
            }
            DrawItem::TextRuns(runs) => {
                for run in &runs.runs {
                    if !run.text.is_empty() {
                        push_text(
                            [run.position[0], run.position[1] + run.dy],
                            &run.text,
                            runs.anchor,
                            runs.baseline,
                            &runs.style,
                            tf,
                            out,
                        );
                    }
                }
            }
        }
    }

    fn push_draw_path(path: &DrawPath, tf: Transform, out: &mut Vec<VectorItem>) {
        let mut cmds = Vec::with_capacity(path.commands.len());
        let mut cur = [0.0_f64; 2];
        let mut sub_start = [0.0_f64; 2];
        for cmd in &path.commands {
            match *cmd {
                DrawPathCommand::MoveTo { end } => {
                    cur = end;
                    sub_start = end;
                    cmds.push(PathCmd::MoveTo(tf.point(end)));
                }
                DrawPathCommand::LineTo { end } => {
                    cur = end;
                    cmds.push(PathCmd::LineTo(tf.point(end)));
                }
                DrawPathCommand::QuadTo { control, end } => {
                    cur = end;
                    cmds.push(PathCmd::QuadTo(tf.point(control), tf.point(end)));
                }
                DrawPathCommand::CubicTo { control1, control2, end } => {
                    cur = end;
                    cmds.push(PathCmd::CubicTo(tf.point(control1), tf.point(control2), tf.point(end)));
                }
                DrawPathCommand::ArcTo { radii, x_axis_rotation_deg, large_arc, clockwise, end } => {
                    arc_to_cubics(cur, end, radii, x_axis_rotation_deg, large_arc, clockwise, tf, &mut cmds);
                    cur = end;
                }
                DrawPathCommand::Close => {
                    cur = sub_start;
                    cmds.push(PathCmd::Close);
                }
            }
        }
        push_path(cmds, &path.paint, tf, out);
    }

    fn push_text(
        pos: [f64; 2],
        text: &str,
        anchor: DrawTextAnchor,
        baseline: DrawTextBaseline,
        style: &DrawTextStyle,
        tf: Transform,
        out: &mut Vec<VectorItem>,
    ) {
        let color = tf.color(style.fill);
        if color.a <= 0.0 {
            return;
        }
        let [x, y] = tf.point(pos);
        let font_size = ((style.size as f32) * tf.scale()).max(1.0);
        let bold = style.weight.is_some_and(|w| w >= 600);
        let italic = matches!(style.style, DrawFontStyle::Italic | DrawFontStyle::Oblique);
        let monospace = style.families.iter().any(|f| {
            matches!(f, DrawFontFamily::Generic(DrawGenericFontFamily::Monospace))
                || matches!(f, DrawFontFamily::Named(n) if n.to_ascii_lowercase().contains("mono") || n.to_ascii_lowercase().contains("code"))
        });
        let anchor = match anchor {
            DrawTextAnchor::Start => TextAnchor::Start,
            DrawTextAnchor::Middle => TextAnchor::Middle,
            DrawTextAnchor::End => TextAnchor::End,
        };
        let baseline = match baseline {
            DrawTextBaseline::Alphabetic => TextBaseline::Alphabetic,
            DrawTextBaseline::Central => TextBaseline::Central,
            DrawTextBaseline::Middle => TextBaseline::Middle,
        };
        out.push(VectorItem::Text {
            x,
            y,
            text: text.to_string(),
            font_size,
            bold,
            italic,
            monospace,
            anchor,
            baseline,
            color,
        });
    }

    fn rect_commands(x: f64, y: f64, w: f64, h: f64, r: f64, tf: Transform) -> Vec<PathCmd> {
        let r = r.max(0.0).min(w * 0.5).min(h * 0.5);
        if r <= 0.01 {
            return vec![
                PathCmd::MoveTo(tf.point([x, y])),
                PathCmd::LineTo(tf.point([x + w, y])),
                PathCmd::LineTo(tf.point([x + w, y + h])),
                PathCmd::LineTo(tf.point([x, y + h])),
                PathCmd::Close,
            ];
        }
        // Standard kappa for quarter-circle cubic Bezier approximation.
        let k = r * 0.552_284_749_830_793_6;
        vec![
            PathCmd::MoveTo(tf.point([x + r, y])),
            PathCmd::LineTo(tf.point([x + w - r, y])),
            PathCmd::CubicTo(tf.point([x + w - r + k, y]), tf.point([x + w, y + r - k]), tf.point([x + w, y + r])),
            PathCmd::LineTo(tf.point([x + w, y + h - r])),
            PathCmd::CubicTo(
                tf.point([x + w, y + h - r + k]),
                tf.point([x + w - r + k, y + h]),
                tf.point([x + w - r, y + h]),
            ),
            PathCmd::LineTo(tf.point([x + r, y + h])),
            PathCmd::CubicTo(tf.point([x + r - k, y + h]), tf.point([x, y + h - r + k]), tf.point([x, y + h - r])),
            PathCmd::LineTo(tf.point([x, y + r])),
            PathCmd::CubicTo(tf.point([x, y + r - k]), tf.point([x + r - k, y]), tf.point([x + r, y])),
            PathCmd::Close,
        ]
    }

    fn ellipse_commands(cx: f64, cy: f64, rx: f64, ry: f64, tf: Transform) -> Vec<PathCmd> {
        if rx <= 0.0 || ry <= 0.0 {
            return Vec::new();
        }
        let kx = rx * 0.552_284_749_830_793_6;
        let ky = ry * 0.552_284_749_830_793_6;
        vec![
            PathCmd::MoveTo(tf.point([cx + rx, cy])),
            PathCmd::CubicTo(tf.point([cx + rx, cy + ky]), tf.point([cx + kx, cy + ry]), tf.point([cx, cy + ry])),
            PathCmd::CubicTo(tf.point([cx - kx, cy + ry]), tf.point([cx - rx, cy + ky]), tf.point([cx - rx, cy])),
            PathCmd::CubicTo(tf.point([cx - rx, cy - ky]), tf.point([cx - kx, cy - ry]), tf.point([cx, cy - ry])),
            PathCmd::CubicTo(tf.point([cx + kx, cy - ry]), tf.point([cx + rx, cy - ky]), tf.point([cx + rx, cy])),
            PathCmd::Close,
        ]
    }

    /// Converts an SVG endpoint-parameterized elliptical arc into cubic Bezier segments.
    #[allow(clippy::too_many_arguments)]
    fn arc_to_cubics(
        from: [f64; 2],
        to: [f64; 2],
        radii: [f64; 2],
        rot_deg: f64,
        large_arc: bool,
        clockwise: bool,
        tf: Transform,
        out: &mut Vec<PathCmd>,
    ) {
        let (mut rx, mut ry) = (radii[0].abs(), radii[1].abs());
        if (from[0] - to[0]).abs() < 1e-9 && (from[1] - to[1]).abs() < 1e-9 {
            return;
        }
        if rx < 1e-9 || ry < 1e-9 {
            out.push(PathCmd::LineTo(tf.point(to)));
            return;
        }
        let phi = rot_deg.to_radians();
        let (sin_p, cos_p) = phi.sin_cos();
        let dx2 = 0.5 * (from[0] - to[0]);
        let dy2 = 0.5 * (from[1] - to[1]);
        let x1p = cos_p * dx2 + sin_p * dy2;
        let y1p = -sin_p * dx2 + cos_p * dy2;

        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
        if lambda > 1.0 {
            let s = lambda.sqrt();
            rx *= s;
            ry *= s;
        }
        let rx2 = rx * rx;
        let ry2 = ry * ry;
        let x1p2 = x1p * x1p;
        let y1p2 = y1p * y1p;
        let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
        let den = (rx2 * y1p2 + ry2 * x1p2).max(1e-12);
        let sign = if large_arc == clockwise { -1.0 } else { 1.0 };
        let coef = sign * (num / den).sqrt();
        let cxp = coef * (rx * y1p / ry);
        let cyp = coef * (-ry * x1p / rx);

        let cx = cos_p * cxp - sin_p * cyp + 0.5 * (from[0] + to[0]);
        let cy = sin_p * cxp + cos_p * cyp + 0.5 * (from[1] + to[1]);

        let angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
            let dot = ux * vx + uy * vy;
            let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
            let c = (dot / len.max(1e-12)).clamp(-1.0, 1.0);
            let a = c.acos();
            if ux * vy - uy * vx < 0.0 { -a } else { a }
        };

        let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
        let mut dtheta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
        if !clockwise && dtheta > 0.0 {
            dtheta -= 2.0 * PI;
        } else if clockwise && dtheta < 0.0 {
            dtheta += 2.0 * PI;
        }

        let segs = (dtheta.abs() / (PI * 0.5)).ceil().max(1.0) as usize;
        let step = dtheta / segs as f64;
        let alpha = (4.0 / 3.0) * (step * 0.25).tan();

        let map = |x: f64, y: f64| -> [f64; 2] {
            [cx + cos_p * (rx * x) - sin_p * (ry * y), cy + sin_p * (rx * x) + cos_p * (ry * y)]
        };

        for i in 0..segs {
            let t0 = theta1 + i as f64 * step;
            let t1 = t0 + step;
            let (s0, c0) = t0.sin_cos();
            let (s1, c1) = t1.sin_cos();
            let p1 = map(c0 - alpha * s0, s0 + alpha * c0);
            let p2 = map(c1 + alpha * s1, s1 - alpha * c1);
            let p3 = map(c1, s1);
            out.push(PathCmd::CubicTo(tf.point(p1), tf.point(p2), tf.point(p3)));
        }
    }
}

#[cfg(feature = "diagram-draw")]
pub use vector::{
    PathCmd, Rgba, Stroke, TextAnchor, TextBaseline, ThemeAppearance, VectorDiagram, VectorItem, render_vector,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flowchart_and_sequence_validate_and_summarize() {
        let d = parse(&json!({
            "title": "Auth flow",
            "source": "flowchart LR\n  A[Client] --> B[API]\n  B --> C[(DB)]"
        }))
        .unwrap();
        assert_eq!(d.kind, "flowchart");
        assert_eq!(d.title.as_deref(), Some("Auth flow"));
        assert!(d.summary().contains("\"Auth flow\""), "{}", d.summary());
        assert!(d.summary().contains("flowchart"), "{}", d.summary());

        let seq = parse(&json!({
            "title": "Handshake\n  flow",
            "source": "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: Hi"
        }))
        .unwrap();
        assert_eq!(seq.kind, "sequence");
        assert_eq!(seq.title.as_deref(), Some("Handshake flow"));
        assert!(!seq.summary().contains('\n'));
    }

    #[test]
    fn invalid_and_empty_diagrams_return_clear_errors() {
        assert!(parse(&json!({"source": "   "})).unwrap_err().contains("empty"));
        assert!(parse(&json!({"source": "not a mermaid diagram at all"})).is_err());
        let big = "a".repeat(MAX_SOURCE_BYTES + 1);
        assert!(parse(&json!({"source": big})).unwrap_err().contains("maximum"));
    }

    #[test]
    fn unicode_rendering_produces_box_drawing_output() {
        let out = render_unicode("flowchart LR\n  A[Start] --> B[Done]", 80).unwrap();
        assert!(out.contains("Start") && out.contains("Done"), "{out}");
        assert!(out.lines().count() >= 3, "{out}");
        assert!(render_unicode("flowchart LR\n  A[Start] --> B[Done]", 12).is_err());
    }

    #[cfg(feature = "diagram-draw")]
    #[test]
    fn vector_rendering_flattens_paths_and_text_for_light_and_dark() {
        let samples = [
            ("flowchart LR\n  A[Client] -->|HTTP| B[Server]", "Client"),
            ("sequenceDiagram\n  Alice->>Bob: Ping\n  Bob-->>Alice: Pong", "Alice"),
            ("stateDiagram-v2\n  [*] --> Idle\n  Idle --> Running: start", "Idle"),
        ];
        for (src, needle) in samples {
            let light = render_vector(src, ThemeAppearance::Light).unwrap();
            let dark = render_vector(src, ThemeAppearance::Dark).unwrap();
            for scene in [&light, &dark] {
                assert!(scene.width > 0.0 && scene.height > 0.0);
                assert!(scene.items.iter().any(|i| matches!(i, VectorItem::Path { .. })));
                assert!(
                    scene.items.iter().any(|i| matches!(i, VectorItem::Text { text, .. } if text.contains(needle))),
                    "missing {needle} in {src}"
                );
            }
            assert_ne!(light.items, dark.items, "light and dark themes should paint distinct colors for {src}");
        }
    }
}
