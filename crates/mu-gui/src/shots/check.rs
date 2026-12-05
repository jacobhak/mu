//! Render-level guards over every scene `--shots` draws. The headless renderer is wrapped so each frame's painted
//! primitives are kept: the quads (fill, bounds, clip) and the glyph sprites (colour, bounds, clip), with every
//! glyph's character recovered from the atlas key it was drawn from. Glyphs are grouped back into text runs and
//! checked for what was actually drawn, not for what the element tree meant:
//!
//! - contrast: a run's colour over the quads painted behind it, 4.5:1, or 3:1 for the theme's secondary and tertiary
//!   text and for large text;
//! - clipping: a glyph cut by its clip mask (text that overflows and is hidden without an ellipsis);
//! - overflow: a run that sticks out of the quad it sits on.
//!
//! Not seen: a glyph clipped away whole is never painted, so text cut exactly between two glyphs passes; gradients
//! and pictures behind text are not part of the backdrop.
use crate::theme::{Theme, contrast};
use gpui::{
    AtlasKey, AtlasTile, Bounds, DevicePixels, FontId, GlyphId, PlatformAtlas, PlatformHeadlessRenderer,
    PlatformTextSystem, Rgba, ScaledPixels, Scene, Size,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rule {
    Contrast,
    Clipping,
    Overflow,
}

/// Scenes that break a rule, with the reason: `(scene name, theme name or "" for every theme, rule, reason)`.
pub const EXEMPT: &[(&str, &str, Rule, &str)] = &[
    (
        "grown",
        "",
        Rule::Clipping,
        "the composer's text scrolls inside its field: the first line is cut by the field's top edge",
    ),
    (
        "default layout",
        "catppuccin-latte",
        Rule::Contrast,
        "label and tertiary text on the latte fills over the chrome (tab, find field, unfocused selection) hold \
         2.7-4.4:1; the palette is the owner's call",
    ),
];

#[derive(Clone, Copy)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    fn of(b: &Bounds<ScaledPixels>) -> Rect {
        let (x, y) = (b.origin.x.0, b.origin.y.0);
        Rect { x0: x, y0: y, x1: x + b.size.width.0, y1: y + b.size.height.0 }
    }
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
    fn cx(&self) -> f32 {
        (self.x0 + self.x1) / 2.0
    }
    fn cy(&self) -> f32 {
        (self.y0 + self.y1) / 2.0
    }
}

struct Fill {
    order: u32,
    rect: Rect,
    mask: Rect,
    /// `None`: a gradient or pattern, whose colour under a glyph is not known.
    color: Option<Rgba>,
}

#[derive(Clone, Copy)]
struct Glyph {
    order: u32,
    rect: Rect,
    mask: Rect,
    color: Rgba,
    font: FontId,
    id: GlyphId,
    size: f32,
}

#[derive(Default)]
pub struct Frame {
    fills: Vec<Fill>,
    glyphs: Vec<Glyph>,
}

/// Where the renderers of this run leave the last frame they were given.
#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<Frame>>);

impl Capture {
    pub fn take(&self) -> Frame {
        std::mem::take(&mut *self.0.lock().expect("capture lock"))
    }

    /// A factory for `HeadlessAppContext::with_platform`: the platform's renderer, recorded.
    pub fn factory(
        &self,
        inner: fn() -> anyhow::Result<Option<Box<dyn PlatformHeadlessRenderer>>>,
    ) -> impl Fn() -> anyhow::Result<Option<Box<dyn PlatformHeadlessRenderer>>> + 'static {
        let capture = self.clone();
        move || {
            Ok(inner()?.map(|r| {
                let keys = Arc::new(Mutex::new(HashMap::new()));
                // `PlatformHeadlessRenderer::sprite_atlas` hands out an `Arc`, thread-safe or not on a platform.
                #[allow(clippy::arc_with_non_send_sync)]
                let atlas = Arc::new(Atlas { inner: r.sprite_atlas(), keys: keys.clone() });
                Box::new(Recorder { inner: r, atlas, keys, capture: capture.clone() })
                    as Box<dyn PlatformHeadlessRenderer>
            }))
        }
    }
}

type Keys = Arc<Mutex<HashMap<(u32, u8, u32), AtlasKey>>>;

fn slot(t: &AtlasTile) -> (u32, u8, u32) {
    (t.texture_id.index, t.texture_id.kind as u8, t.tile_id.0)
}

struct Atlas {
    inner: Arc<dyn PlatformAtlas>,
    keys: Keys,
}

impl PlatformAtlas for Atlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> anyhow::Result<Option<AtlasTile>> {
        let tile = self.inner.get_or_insert_with(key.clone(), build)?;
        if let Some(t) = &tile {
            self.keys.lock().expect("keys lock").insert(slot(t), key);
        }
        Ok(tile)
    }
    fn remove(&self, key: &AtlasKey) {
        self.inner.remove(key);
    }
    fn contains(&self, key: &AtlasKey) -> bool {
        self.inner.contains(key)
    }
}

struct Recorder {
    inner: Box<dyn PlatformHeadlessRenderer>,
    atlas: Arc<Atlas>,
    keys: Keys,
    capture: Capture,
}

impl Recorder {
    fn record(&self, scene: &Scene) {
        let keys = self.keys.lock().expect("keys lock");
        let mut frame = Frame::default();
        for q in &scene.quads {
            let color = q.background.as_solid().map(Rgba::from);
            if color.is_none_or(|c| c.a > 0.0) {
                frame.fills.push(Fill {
                    order: q.order,
                    rect: Rect::of(&q.bounds),
                    mask: Rect::of(&q.content_mask.bounds),
                    color,
                });
            }
        }
        let sprites =
            scene.monochrome_sprites.iter().map(|s| (s.order, s.tile, s.bounds, s.content_mask.bounds, s.color)).chain(
                scene.subpixel_sprites.iter().map(|s| (s.order, s.tile, s.bounds, s.content_mask.bounds, s.color)),
            );
        for (order, tile, bounds, mask, color) in sprites {
            if let Some(AtlasKey::Glyph(p)) = keys.get(&slot(&tile)) {
                frame.glyphs.push(Glyph {
                    order,
                    rect: Rect::of(&bounds),
                    mask: Rect::of(&mask),
                    color: Rgba::from(color),
                    font: p.font_id,
                    id: p.glyph_id,
                    size: f32::from(p.font_size),
                });
            }
        }
        *self.capture.0.lock().expect("capture lock") = frame;
    }
}

impl PlatformHeadlessRenderer for Recorder {
    fn render_scene_to_image(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<image::RgbaImage> {
        self.record(scene);
        self.inner.render_scene_to_image(scene, size)
    }
    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.record(scene);
        self.inner.render_scene(scene, size)
    }
    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.atlas.clone()
    }
}

/// A line of text as painted: glyphs of one colour, size and clip, side by side.
struct Run {
    glyphs: Vec<Glyph>,
}

fn same(a: &Rgba, b: &Rgba) -> bool {
    (a.r - b.r).abs() < 0.004 && (a.g - b.g).abs() < 0.004 && (a.b - b.b).abs() < 0.004 && (a.a - b.a).abs() < 0.004
}

/// Glyphs join a run when they look alike and sit side by side. A chip (a host pill) ends its run when its edge falls
/// clear in the gap before the next glyph; text running across the edge stays one run, so its overflow is seen.
fn runs(glyphs: &[Glyph], frame: &Frame) -> Vec<Run> {
    let chip_between = |a: &Glyph, b: &Glyph| {
        behind(frame, a.order, a.rect.cx(), a.rect.cy())
            .last()
            .is_some_and(|f| f.rect.x1 >= a.rect.x1 + 1.0 && f.rect.x1 <= b.rect.x0 - 1.0)
    };
    let mut sorted: Vec<Glyph> = glyphs.to_vec();
    sorted.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
    let mut out: Vec<Run> = vec![];
    for g in sorted {
        let home = out
            .iter_mut()
            .filter(|r| {
                let last = r.glyphs.last().expect("a glyph");
                !chip_between(last, &g)
                    && same(&last.color, &g.color)
                    && last.size == g.size
                    && last.mask.x0 == g.mask.x0
                    && last.mask.y0 == g.mask.y0
                    && last.mask.x1 == g.mask.x1
                    && last.mask.y1 == g.mask.y1
                    && (last.rect.cy() - g.rect.cy()).abs() < g.size * 0.6
                    && g.rect.x0 - last.rect.x1 < g.size * 1.2
            })
            .min_by(|a, b| {
                let d = |r: &Run| (g.rect.x0 - r.glyphs.last().expect("a glyph").rect.x1).abs();
                d(a).total_cmp(&d(b))
            });
        match home {
            Some(r) => r.glyphs.push(g),
            None => out.push(Run { glyphs: vec![g] }),
        }
    }
    out
}

/// Characters a font draws as which glyph ids, filled on demand.
pub struct Chars {
    text: Option<Arc<dyn PlatformTextSystem>>,
    fonts: HashMap<FontId, HashMap<GlyphId, char>>,
}

impl Chars {
    fn of(&mut self, font: FontId, id: GlyphId) -> char {
        let text = &self.text;
        let map = self.fonts.entry(font).or_insert_with(|| {
            let mut m = HashMap::new();
            for c in (0x20u32..0x3000).filter_map(char::from_u32) {
                if let Some(g) = text.as_ref().and_then(|t| t.glyph_for_char(font, c)) {
                    m.entry(g).or_insert(c);
                }
            }
            m
        });
        map.get(&id).copied().unwrap_or('\u{fffd}')
    }
}

fn text_of(run: &Run, chars: &mut Chars) -> String {
    let mut s = String::new();
    let mut prev: Option<&Glyph> = None;
    for g in &run.glyphs {
        if prev.is_some_and(|p| g.rect.x0 - p.rect.x1 > g.size * 0.14) {
            s.push(' ');
        }
        s.push(chars.of(g.font, g.id));
        prev = Some(g);
    }
    s
}

/// The colour under a glyph, or `None` when a gradient is the last thing painted there.
fn flatten(fills: &[&Fill]) -> Option<[f32; 3]> {
    let mut under = Some([0.0f32; 3]);
    for f in fills {
        under = match (f.color, under) {
            (None, _) => None,
            (Some(c), _) if c.a >= 0.99 => Some([c.r, c.g, c.b]),
            (Some(c), Some(u)) => {
                Some([c.r * c.a + u[0] * (1.0 - c.a), c.g * c.a + u[1] * (1.0 - c.a), c.b * c.a + u[2] * (1.0 - c.a)])
            }
            (Some(_), None) => None,
        };
    }
    under
}

fn rgb8(c: [f32; 3]) -> (u8, u8, u8) {
    let m = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    (m(c[0]), m(c[1]), m(c[2]))
}

/// The fills behind a glyph at `(x, y)`, bottom to top.
fn behind(frame: &Frame, order: u32, x: f32, y: f32) -> Vec<&Fill> {
    let mut v: Vec<&Fill> =
        frame.fills.iter().filter(|f| f.order <= order && f.rect.contains(x, y) && f.mask.contains(x, y)).collect();
    v.sort_by_key(|f| f.order);
    v
}

/// The minimum for ink of one of the theme's text roles: 3:1 for secondary and tertiary text and for large text,
/// 4.5:1 for the rest. `None` for any other colour (status hues, syntax, dimmed text).
fn role_minimum(t: &Theme, g: &Glyph) -> Option<f64> {
    let is = |c: gpui::Hsla| same(&Rgba::from(c), &g.color);
    let big = g.size >= 24.0;
    if is(t.secondary) || is(t.tertiary) {
        Some(3.0)
    } else if is(t.text) || is(t.label) || is(t.on_selection) {
        Some(if big { 3.0 } else { 4.5 })
    } else {
        None
    }
}

/// Non-role ink under this is unreadable whatever it is for.
const ILLEGIBLE: f64 = 3.0;

/// What a check found: `failing` stops the run, `advisory` is printed.
#[derive(Default)]
pub struct Findings {
    pub failing: Vec<String>,
    pub advisory: Vec<String>,
}

/// Every problem in one drawn scene, as `scene (theme): text "…" at x,y: problem`.
pub fn check(scene: &str, theme: &Theme, w: f32, h: f32, frame: &Frame, chars: &mut Chars) -> Findings {
    let mut found = Findings::default();
    let exempt =
        |rule| EXEMPT.iter().any(|(s, t, r, _)| *s == scene && (t.is_empty() || *t == theme.name) && *r == rule);
    let window = Rect { x0: 0.0, y0: 0.0, x1: w, y1: h };
    for run in runs(&frame.glyphs, frame) {
        let text = text_of(&run, chars);
        let first = run.glyphs[0];
        let last = run.glyphs[run.glyphs.len() - 1];
        let at = format!("{scene} ({}): text \"{text}\" at {:.0},{:.0}", theme.name, first.rect.x0, first.rect.y0);
        let ellipsis = chars.of(last.font, last.id) == '…';

        if !exempt(Rule::Contrast) {
            let worst = run
                .glyphs
                .iter()
                .filter(|g| window.contains(g.rect.cx(), g.rect.cy()))
                .filter_map(|g| {
                    let under = flatten(&behind(frame, g.order, g.rect.cx(), g.rect.cy()))?;
                    let a = g.color.a;
                    let ink = [
                        g.color.r * a + under[0] * (1.0 - a),
                        g.color.g * a + under[1] * (1.0 - a),
                        g.color.b * a + under[2] * (1.0 - a),
                    ];
                    let role = role_minimum(theme, g);
                    let needs = role.unwrap_or(ILLEGIBLE);
                    Some((contrast(rgb8(ink), rgb8(under)), needs, role.is_some(), under))
                })
                .min_by(|a, b| (a.0 - a.1).total_cmp(&(b.0 - b.1)));
            if let Some((ratio, needs, role, under)) = worst.filter(|w| w.0 < w.1) {
                let (r, g, b) = rgb8(under);
                let msg = format!("{at}: contrast {ratio:.2}:1 against #{r:02x}{g:02x}{b:02x}, needs {needs}:1");
                if role { found.failing.push(msg) } else { found.advisory.push(msg) }
            }
        }

        if !exempt(Rule::Clipping) {
            // The scene's own edge is a viewport: rows scrolled half out of it are not a defect. Raster bounds
            // carry a pixel or two of padding, so only a cut of more than a fifth of the text size counts.
            let cut = run
                .glyphs
                .iter()
                .map(|g| {
                    let (m, r) = (g.mask, g.rect);
                    // A mask taller than a few lines, or thinner than the text, is a scrolling viewport (or a
                    // row cut by one), which cuts by design.
                    let scrolls = m.y1 - m.y0 > 3.0 * g.size || m.y1 - m.y0 < g.size;
                    let side = |hidden: f32, mask_edge: f32, window_edge: f32, viewport: bool| {
                        if viewport || (mask_edge - window_edge).abs() < 1.0 { 0.0 } else { hidden }
                    };
                    side(m.x0 - r.x0, m.x0, 0.0, false)
                        .max(side(r.x1 - m.x1, m.x1, w, false))
                        .max(side(m.y0 - r.y0, m.y0, 0.0, scrolls))
                        .max(side(r.y1 - m.y1, m.y1, h, scrolls))
                })
                .fold(0.0f32, f32::max);
            if cut > (first.size * 0.2).max(2.0) {
                let how = if ellipsis { "" } else { ", without an ellipsis" };
                found.failing.push(format!("{at}: cut off by its clip ({cut:.0}px hidden{how})"));
            }
        }

        if !exempt(Rule::Overflow) {
            let ink =
                |f: fn(&Glyph) -> f32, pick: fn(f32, f32) -> f32, from: f32| run.glyphs.iter().map(f).fold(from, pick);
            let (left, right) = (ink(|g| g.rect.x0, f32::min, f32::MAX), ink(|g| g.rect.x1, f32::max, f32::MIN));
            let (top, bottom) = (ink(|g| g.rect.y0, f32::min, f32::MAX), ink(|g| g.rect.y1, f32::max, f32::MIN));
            // The box is the topmost fill under the first glyph that spans the run's height and holds most of its
            // width: a chip behind one word of the line is not what the line sits in.
            let held = |f: &Fill| (right.min(f.rect.x1) - left.max(f.rect.x0)).max(0.0) >= 0.6 * (right - left);
            let container = behind(frame, first.order, first.rect.cx(), first.rect.cy())
                .into_iter()
                .rev()
                .find(|f| f.rect.y0 <= top + 1.0 && f.rect.y1 >= bottom - 1.0 && held(f));
            let bound = container.map_or(window, |f| f.rect);
            let out = (bound.x0 - left).max(right - bound.x1);
            if out > 1.0 {
                found.failing.push(format!("{at}: sticks out of the box it sits in by {out:.0}px"));
            }
        }
    }
    found
}

pub fn chars(text: Arc<dyn PlatformTextSystem>) -> Chars {
    Chars { text: Some(text), fonts: HashMap::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONT: FontId = FontId(0);

    fn chars() -> Chars {
        let map = (0x20u32..0x7f).map(|c| (GlyphId(c), char::from_u32(c).expect("ascii"))).collect();
        Chars { text: None, fonts: HashMap::from([(FONT, map)]) }
    }

    fn fill(order: u32, rect: Rect, color: gpui::Hsla) -> Fill {
        Fill { order, rect, mask: rect, color: Some(Rgba::from(color)) }
    }

    /// `text` as glyph sprites of 7px advance and 10px ink at `(x, y)`, clipped to `mask`.
    fn glyphs(text: &str, x: f32, y: f32, color: gpui::Hsla, mask: Rect) -> Vec<Glyph> {
        text.chars()
            .enumerate()
            .filter(|(_, c)| *c != ' ')
            .map(|(i, c)| {
                let x0 = x + 7.0 * i as f32;
                Glyph {
                    order: 2,
                    rect: Rect { x0, y0: y, x1: x0 + 6.0, y1: y + 10.0 },
                    mask,
                    color: Rgba::from(color),
                    font: FONT,
                    id: GlyphId(c as u32),
                    size: 13.0,
                }
            })
            .collect()
    }

    const SCENE: Rect = Rect { x0: 0.0, y0: 0.0, x1: 300.0, y1: 100.0 };

    fn findings(t: &Theme, fills: Vec<Fill>, glyphs: Vec<Glyph>) -> Findings {
        check("fixture", t, 300.0, 100.0, &Frame { fills, glyphs }, &mut chars())
    }

    #[test]
    fn a_title_in_the_label_colour_on_the_selection_fails_and_the_selection_colour_passes() {
        let t = Theme::build(0);
        let row = Rect { x0: 10.0, y0: 10.0, x1: 200.0, y1: 40.0 };
        let on = |ink| {
            let fills = vec![fill(0, SCENE, t.window), fill(1, row, t.selection)];
            findings(&t, fills, glyphs("Fix flaky test", 20.0, 20.0, ink, row))
        };
        let bad = on(t.label);
        assert_eq!(bad.failing.len(), 1, "{:?}", bad.failing);
        assert!(bad.failing[0].contains("text \"Fix flaky test\"") && bad.failing[0].contains("contrast"));
        assert!(on(t.on_selection).failing.is_empty());
    }

    #[test]
    fn text_past_the_box_it_sits_in_fails_and_so_does_text_cut_by_a_clip() {
        let t = Theme::build(0);
        let chip = Rect { x0: 10.0, y0: 10.0, x1: 80.0, y1: 40.0 };
        let fills = vec![fill(0, SCENE, t.window), fill(1, chip, t.raised)];
        let out = findings(&t, fills, glyphs("too long!!!", 15.0, 20.0, t.label, SCENE));
        assert!(out.failing.iter().any(|f| f.contains("sticks out of the box")), "{:?}", out.failing);

        let clip = Rect { x0: 10.0, y0: 10.0, x1: 80.0, y1: 40.0 };
        let fills = vec![fill(0, SCENE, t.window)];
        let sprites = glyphs("a label that is far too long", 15.0, 20.0, t.label, clip)
            .into_iter()
            .filter(|g| g.rect.x0 < clip.x1)
            .collect();
        let cut = findings(&t, fills, sprites);
        assert!(cut.failing.iter().any(|f| f.contains("cut off by its clip")), "{:?}", cut.failing);
    }

    #[test]
    fn a_chip_and_the_text_just_after_it_are_two_runs() {
        let t = Theme::build(0);
        let pill = Rect { x0: 10.0, y0: 15.0, x1: 42.0, y1: 35.0 };
        let fills = vec![fill(0, SCENE, t.window), fill(1, pill, t.raised)];
        let mut g = glyphs("here", 13.0, 20.0, t.secondary, SCENE);
        g.extend(glyphs("3d", 44.0, 20.0, t.secondary, SCENE));
        let out = findings(&t, fills, g);
        assert!(out.failing.is_empty(), "{:?}", out.failing);
    }

    #[test]
    fn text_that_fits_with_the_theme_roles_is_clean() {
        let t = Theme::build(0);
        let card = Rect { x0: 10.0, y0: 10.0, x1: 200.0, y1: 40.0 };
        let fills = vec![fill(0, SCENE, t.window), fill(1, card, t.raised)];
        let mut g = glyphs("Title", 20.0, 14.0, t.label, card);
        g.extend(glyphs("meta line", 20.0, 26.0, t.secondary, card));
        let out = findings(&t, fills, g);
        assert!(out.failing.is_empty() && out.advisory.is_empty(), "{:?}", out.failing);
    }
}
