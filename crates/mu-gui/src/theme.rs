//! A mu palette resolved to the roles the views use. The palette gives the hues and the backgrounds; how those are
//! layered, how text steps down, and every size follow Apple's Human Interface Guidelines and the values AppKit
//! reports on macOS.
use gpui::{BoxShadow, FontWeight, Hsla, point, px, rgb};
use std::collections::HashMap;

pub type Rgb = (u8, u8, u8);

/// The sans and monospace families, most wanted first; nothing is bundled. On macOS the system UI font is a name
/// no list shows, so it is the only entry. `SF Mono` is a family only where Apple's developer font is installed (the
/// system's own copy is a hidden `.SF NS Mono` no name reaches), and Core Text answers a name it lacks with
/// Helvetica rather than an error, so a family is chosen from what the machine lists. On Linux the generic names
/// (`sans-serif`, `monospace`) are not families to GPUI's text system, which draws no text for a name it lacks, so
/// the families are common installed ones. The last of each is the one used when none is listed.
#[cfg(target_os = "macos")]
const SANS_FAMILIES: &[&str] = &[".SystemUIFont"];
#[cfg(not(target_os = "macos"))]
const SANS_FAMILIES: &[&str] =
    &["Inter", "Noto Sans", "Cantarell", "Ubuntu", "Open Sans", "Liberation Sans", "DejaVu Sans", "sans-serif"];
#[cfg(target_os = "macos")]
const MONO_FAMILIES: &[&str] = &["SF Mono", "Menlo"];
#[cfg(not(target_os = "macos"))]
const MONO_FAMILIES: &[&str] = &["DejaVu Sans Mono", "Noto Sans Mono", "Liberation Mono", "Ubuntu Mono", "monospace"];

static SANS_FAMILY: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
static MONO_FAMILY: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The sans family `resolve_fonts` chose; before it runs (the tests), the last one.
pub fn sans() -> &'static str {
    SANS_FAMILY.get().copied().unwrap_or(SANS_FAMILIES[SANS_FAMILIES.len() - 1])
}

/// The monospace family `resolve_fonts` chose; before it runs (the tests), the last one.
pub fn mono() -> &'static str {
    MONO_FAMILY.get().copied().unwrap_or(MONO_FAMILIES[MONO_FAMILIES.len() - 1])
}

fn choose(families: &'static [&'static str], installed: &[String]) -> &'static str {
    families.iter().copied().find(|f| installed.iter().any(|n| n == f)).unwrap_or(families[families.len() - 1])
}

/// Chooses the sans and monospace families from the fonts installed, once, before any text is laid out.
pub fn resolve_fonts(installed: &[String]) {
    SANS_FAMILY.get_or_init(|| choose(SANS_FAMILIES, installed));
    MONO_FAMILY.get_or_init(|| choose(MONO_FAMILIES, installed));
}

/// A text style: size and line height in points, and its weight.
#[derive(Clone, Copy, Debug)]
pub struct TextStyle {
    pub size: f32,
    pub line: f32,
    pub weight: FontWeight,
    /// The weight the style takes when emphasized.
    pub emphasized: FontWeight,
}

const fn style(size: f32, line: f32, weight: FontWeight, emphasized: FontWeight) -> TextStyle {
    TextStyle { size, line, weight, emphasized }
}

/// Text styles: airy 14.5/24 prose for reading, legible UI chrome for bars and lists, and balanced 13/21 code.
pub mod ty {
    use super::{TextStyle, style};
    use gpui::FontWeight as W;
    pub const TITLE2: TextStyle = style(18., 25., W::NORMAL, W::BOLD);
    pub const TITLE3: TextStyle = style(16., 23., W::NORMAL, W::SEMIBOLD);
    pub const HEADLINE: TextStyle = style(14.5, 21., W::SEMIBOLD, W::BOLD);
    /// Long-form reading prose (transcript replies, user prompts, documents).
    pub const PROSE: TextStyle = style(14.5, 24., W::NORMAL, W::SEMIBOLD);
    /// Interface text (sidebars, menus, buttons, tabs, rows).
    pub const BODY: TextStyle = style(13.5, 19., W::NORMAL, W::SEMIBOLD);
    pub const CALLOUT: TextStyle = style(13., 19., W::NORMAL, W::SEMIBOLD);
    pub const SUBHEADLINE: TextStyle = style(12., 17., W::NORMAL, W::SEMIBOLD);
    /// Monospace for commands, code blocks, diffs, and inline technical tokens.
    pub const CODE: TextStyle = style(13., 21., W::NORMAL, W::BOLD);
}

/// Spacing, heights and radii.
pub mod metrics {
    /// Between an icon and its text, and inside a compact row.
    pub const GRID: f32 = 6.0;
    /// Between siblings in a row or a column.
    pub const STACK: f32 = 8.0;
    /// Between paragraphs and blocks inside markdown prose.
    pub const PARA_GAP: f32 = 14.0;
    /// Vertical breathing room before a new user turn in the transcript.
    pub const TURN_GAP: f32 = 28.0;
    /// Maximum reading width of the transcript and composer column.
    pub const PROSE_MAX_W: f32 = 780.0;
    /// Intercell spacing between table columns.
    pub const COLUMN: f32 = 17.0;
    /// Outline indentation per level.
    pub const INDENT: f32 = 12.0;
    /// Padding around an element with a bezel: inside cards, the dock, the composer and overlays.
    pub const PAD: f32 = 14.0;
    /// Padding around an element without one.
    pub const PAD_WIDE: f32 = 24.0;
    /// Source-list and table row height.
    pub const ROW_H: f32 = 28.0;
    /// Regular and small control heights.
    pub const CONTROL_H: f32 = 28.0;
    pub const CONTROL_H_SM: f32 = 22.0;
    /// Control, row, and chip corner radius.
    pub const RADIUS: f32 = 6.0;
    /// Card and container corner radius.
    pub const CARD_RADIUS: f32 = 10.0;
    /// The window's title bar height on this macOS, measured; the tab bar sits in it, after the window controls.
    pub const TITLE_BAR_H: f32 = 32.0;
    /// Where the window controls end, measured, so the tabs start after them.
    pub const TRAFFIC_LIGHTS_W: f32 = 76.0;
    /// The split view's divider (HIG split-views#macOS).
    pub const DIVIDER: f32 = 1.0;
    pub const STATUS_BAR_H: f32 = ROW_H;
    /// The narrowest a banner's message gets before its buttons wrap to the next line.
    pub const BANNER_TEXT_MIN_W: f32 = 180.0;
    /// The width of the buttons in the agent list's Updates card, so they line up.
    pub const UPDATE_BUTTON_W: f32 = 96.0;
    pub const LEFT_BAR_W: f32 = 260.0;
    pub const BAR_MIN_W: f32 = 180.0;
    pub const RIGHT_BAR_W: f32 = 300.0;
    /// The right bar while it shows the PR panel: wide enough for a check's name, its log link and `Send to agent`.
    pub const PR_BAR_W: f32 = 380.0;
    /// The palette's width, which the setup panel shares (the owner's decision), and the jump panel's size, the
    /// setup panel's tallest.
    pub const PALETTE_W: f32 = 640.0;
    pub const FLOAT_W: f32 = 820.0;
    pub const FLOAT_H: f32 = 620.0;
    /// AppKit's regular checkbox and `NSSwitch`, read on macOS 27 (`intrinsicContentSize`).
    pub const CHECKBOX: f32 = 16.0;
    pub const SWITCH_W: f32 = 54.0;
    pub const SWITCH_H: f32 = 24.0;
    /// An image thumbnail's box in the transcript (the owner's accepted default).
    pub const THUMB: f32 = 64.0;

    /// A container's radius, concentric with the rounded things inside it (HIG toolbars#Best-practices).
    pub const fn concentric(inner: f32, padding: f32) -> f32 {
        inner + padding
    }
    /// A capsule: half the height.
    pub const fn capsule(height: f32) -> f32 {
        height / 2.0
    }
}

const PALETTES: &[(&str, &str)] = &[
    ("noir", include_str!("../../mu-front/src/palettes/noir.toml")),
    ("catppuccin", include_str!("../../mu-front/src/palettes/catppuccin.toml")),
    ("tokyo-night", include_str!("../../mu-front/src/palettes/tokyo-night.toml")),
    ("catppuccin-latte", include_str!("../../mu-front/src/palettes/catppuccin-latte.toml")),
    ("flexoki-light", include_str!("../../mu-front/src/palettes/flexoki-light.toml")),
];

pub fn palette_names() -> Vec<&'static str> {
    PALETTES.iter().map(|(n, _)| *n).collect()
}

pub struct Palette {
    rgb: HashMap<String, Rgb>,
}

fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    // gate: allow(swallowed-error) a value that is not a hex colour is None: the palette file's other lines are skipped
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((p(0)?, p(2)?, p(4)?))
}

fn luminance((r, g, b): Rgb) -> f64 {
    let lin = |c: u8| {
        let c = c as f64 / 255.0;
        if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

pub(crate) fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `a` moved `f` (0..1) of the way to `b`: an opaque `b` at alpha `f` over `a`.
pub fn over(a: Rgb, b: Rgb, f: f32) -> Rgb {
    let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f).round().clamp(0.0, 255.0) as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

fn hsla((r, g, b): Rgb) -> Hsla {
    rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into()
}

fn alpha(c: Rgb, a: f32) -> Hsla {
    let mut h = hsla(c);
    h.a = a;
    h
}

/// Text roles whose ink, at AppKit's alpha, falls short of the contrast the test holds them to: `(palette, role,
/// lightness, alpha)`. The lightness replaces the ink's; the alpha stays unless one is given (the tertiary step of a
/// light ink cannot reach 3:1 at its own alpha, so it is opaque).
const LIGHTNESS: &[(&str, &str, f32, Option<f32>)] = &[
    ("tokyo-night", "tertiary", 0.863, None),
    ("catppuccin-latte", "label", 0.343, None),
    ("catppuccin-latte", "secondary", 0.139, None),
    ("catppuccin-latte", "tertiary", 0.55, Some(1.0)),
    ("catppuccin-latte", "ok", 0.34, None),
    ("catppuccin-latte", "warn", 0.40, None),
    ("flexoki-light", "tertiary", 0.52, Some(1.0)),
];

/// The `merged` hue of each palette: Apple's systemPurple at increased contrast (HIG color#Specifications), of the
/// palette's appearance: dark `#DA8FFF`, light `#8944AB`.
const MERGED: &[(&str, Rgb)] = &[
    ("noir", (0xDA, 0x8F, 0xFF)),
    ("catppuccin", (0xDA, 0x8F, 0xFF)),
    ("tokyo-night", (0xDA, 0x8F, 0xFF)),
    ("catppuccin-latte", (0x89, 0x44, 0xAB)),
    ("flexoki-light", (0x89, 0x44, 0xAB)),
];

fn lightened(palette: &str, role: &str, c: Hsla) -> Hsla {
    match LIGHTNESS.iter().find(|(p, r, ..)| *p == palette && *r == role) {
        Some(&(_, _, l, a)) => Hsla { l, a: a.unwrap_or(c.a), ..c },
        None => c,
    }
}

impl Palette {
    /// `key = "#rrggbb"` lines only, which is all the bundled palettes use.
    pub fn parse(text: &str) -> Option<Self> {
        let mut rgb = HashMap::new();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            if let Some(c) = parse_hex(v.trim().trim_matches('"')) {
                rgb.insert(k.trim().to_string(), c);
            }
        }
        for (to, from) in
            [("bright_foreground", "foreground"), ("selection", "selection_background"), ("orange", "yellow")]
        {
            if !rgb.contains_key(to)
                && let Some(c) = rgb.get(from).copied()
            {
                rgb.insert(to.into(), c);
            }
        }
        rgb.get("background")?;
        rgb.get("foreground")?;
        Some(Self { rgb })
    }

    fn get(&self, k: &str) -> Rgb {
        self.rgb.get(k).copied().unwrap_or((128, 128, 128))
    }
}

/// Alpha steps AppKit uses on macOS, read from `NSColor` in the light and dark appearances.
struct Steps {
    label: f32,
    secondary: f32,
    tertiary: f32,
    separator: f32,
    /// `systemFill`, `quaternarySystemFill`.
    fill: f32,
    fill_faint: f32,
    /// `unemphasizedSelectedContentBackgroundColor` over `windowBackgroundColor`, as an alpha of the ink.
    unemphasized: f32,
    /// `underPageBackgroundColor` over `windowBackgroundColor`, as an alpha of the ink.
    under_page: f32,
}

const LIGHT: Steps = Steps {
    label: 0.847,
    secondary: 0.498,
    tertiary: 0.259,
    separator: 0.100,
    fill: 0.098,
    fill_faint: 0.027,
    unemphasized: 0.137,
    under_page: 0.035,
};

const DARK: Steps = Steps {
    label: 0.900,
    secondary: 0.640,
    tertiary: 0.450,
    separator: 0.120,
    fill: 0.098,
    fill_faint: 0.027,
    unemphasized: 0.178,
    under_page: 0.044,
};

/// Every colour a view may use.
#[derive(Clone, Debug)]
pub struct Theme {
    pub name: &'static str,
    pub dark: bool,

    // Text: the palette's ink at AppKit's label alphas, so each step holds on any surface.
    /// `textColor`: prose and typed text.
    pub text: Hsla,
    /// `labelColor`: interface text.
    pub label: Hsla,
    /// `secondaryLabelColor`: meta lines, subheadings, column headers.
    pub secondary: Hsla,
    /// `tertiaryLabelColor`: hints, line numbers, idle states.
    pub tertiary: Hsla,
    /// `separatorColor`: hairlines and dividers.
    pub separator: Hsla,

    // Fills, laid over whatever surface is below.
    /// `systemFill`: a box on a surface (cards, the dock, the composer, chips, code boxes).
    pub fill: Hsla,
    /// `quaternarySystemFill`: hover.
    pub fill_faint: Hsla,

    // Selection and focus.
    /// `selectedContentBackgroundColor`: the selected row of the focused list.
    pub selection: Hsla,
    /// Text on `selection`.
    pub on_selection: Hsla,
    /// `unemphasizedSelectedContentBackgroundColor`: the selected row of a list without focus.
    pub selection_unfocused: Hsla,
    /// The focused tile's edge (the owner's `accent_soft`).
    pub focus_ring: Hsla,
    /// `selectedTextBackgroundColor`: the transcript cursor and a text selection. AppKit draws it in the accent's
    /// hue at a fixed saturation and lightness per appearance (read on macOS 27: 100 %/85 % light, 38 %/40 % dark).
    pub text_selection: Hsla,
    /// `unemphasizedSelectedTextBackgroundColor`: marks, and a selection without focus (the same ink step as
    /// `selection_unfocused`, read on macOS 27). Phase 6's pointer selection uses it.
    pub text_selection_unfocused: Hsla,

    // Hue carries state and interaction only.
    pub accent: Hsla,
    /// `NSSwitch`'s knob: white on either appearance.
    pub switch_knob: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub err: Hsla,
    /// A merged PR or a closed issue: violet, as GitHub draws it.
    pub merged: Hsla,
    /// Diff bands: the whole line at `systemFill`'s alpha, the changed part at `tertiaryLabel`'s.
    pub add_line: Hsla,
    pub add_span: Hsla,
    pub del_line: Hsla,
    pub del_span: Hsla,

    // Code: the palette's syntax hues.
    pub syn_keyword: Hsla,
    pub syn_string: Hsla,
    pub syn_number: Hsla,
    pub syn_comment: Hsla,

    // Surfaces.
    /// A tile or a bar: `windowBackgroundColor`, the palette's background.
    pub window: Hsla,
    /// Behind the tiles and under the tab and status bars: `underPageBackgroundColor`'s step off the window.
    pub chrome: Hsla,
    /// An unfocused tile (the owner's sunk background).
    pub sunk: Hsla,
    /// A card surface (tool headers, review cards, todo cards): lifted off `window` with a crisp `border`.
    pub surface: Hsla,
    /// A recessed code/output well inside a card: darker than `window` in dark themes, softly inset in light.
    pub well: Hsla,
    /// Subtle hairline border for cards and wells.
    pub border: Hsla,
    /// Inline code pill background in prose.
    pub code_bg: Hsla,
    /// Subtle success badge fill (e.g. completed todo count).
    pub ok_soft: Hsla,
    /// Overlays: palettes, menus, the floating panel.
    pub raised: Hsla,
    /// Behind overlays: the HIG's 35% dark dimming layer (materials#Liquid-Glass).
    pub scrim: Hsla,
}

impl Theme {
    pub fn build(palette: usize) -> Self {
        let (name, text) = PALETTES[palette % PALETTES.len()];
        let pal = Palette::parse(text).expect("bundled palette parses");
        let bg = pal.get("background");
        let ink = pal.get("bright_foreground");
        let accent = pal.rgb.get("accent").copied().unwrap_or_else(|| pal.get("blue"));
        let dark = luminance(bg) < luminance(ink);
        let s = if dark { &DARK } else { &LIGHT };
        let (green, red) = (pal.get("green"), pal.get("red"));
        // White text on the selection, as AppKit draws it, unless the palette's accent is too light for that; then
        // the background, whichever reaches the HIG's 4.5:1 first.
        let on_selection = if contrast(accent, (255, 255, 255)) >= 4.5 { (255, 255, 255) } else { bg };
        let h = hsla;
        Self {
            name,
            dark,
            text: h(ink),
            label: lightened(name, "label", alpha(ink, s.label)),
            secondary: lightened(name, "secondary", alpha(ink, s.secondary)),
            tertiary: lightened(name, "tertiary", alpha(ink, s.tertiary)),
            separator: alpha(ink, s.separator),
            fill: alpha(ink, s.fill),
            fill_faint: alpha(ink, s.fill_faint),
            selection: h(accent),
            on_selection: h(on_selection),
            selection_unfocused: alpha(ink, s.unemphasized),
            focus_ring: h(over(bg, accent, 0.55)),
            text_selection: {
                let a = hsla(accent);
                if a.s < 0.05 {
                    if dark { gpui::hsla(0.0, 0.0, 0.28, 1.0) } else { gpui::hsla(0.0, 0.0, 0.82, 1.0) }
                } else if dark {
                    gpui::hsla(a.h, 0.38, 0.40, 1.0)
                } else {
                    gpui::hsla(a.h, 1.0, 0.85, 1.0)
                }
            },
            text_selection_unfocused: alpha(ink, s.unemphasized),
            accent: h(accent),
            switch_knob: gpui::white(),
            ok: lightened(name, "ok", h(green)),
            warn: lightened(name, "warn", h(pal.get("yellow"))),
            err: h(red),
            merged: h(MERGED
                .iter()
                .find(|(p, _)| *p == name)
                .map_or(if dark { (0xDA, 0x8F, 0xFF) } else { (0x89, 0x44, 0xAB) }, |(_, c)| *c)),
            add_line: alpha(green, s.fill),
            add_span: alpha(green, 0.25),
            del_line: alpha(red, s.fill),
            del_span: alpha(red, 0.25),
            syn_keyword: h(pal.get("magenta")),
            syn_string: h(green),
            syn_number: h(pal.get("orange")),
            syn_comment: alpha(ink, s.secondary),
            window: h(bg),
            chrome: h(over(bg, ink, s.under_page)),
            sunk: h(pal.get("dark_background")),
            surface: h(if dark { over(bg, ink, 0.045) } else { over(bg, (255, 255, 255), 0.72) }),
            well: h(if dark { pal.get("dark_background") } else { over(bg, ink, 0.04) }),
            border: alpha(ink, if dark { 0.10 } else { 0.11 }),
            code_bg: alpha(ink, if dark { 0.075 } else { 0.06 }),
            ok_soft: alpha(green, if dark { 0.12 } else { 0.10 }),
            raised: h(if dark { pal.get("lighter_background") } else { bg }),
            scrim: gpui::hsla(0.0, 0.0, 0.0, 0.35),
        }
    }

    /// The shadow under an overlay. The HIG gives no values; these are the sketch's and only overlays have one.
    pub fn overlay_shadow(&self) -> Vec<BoxShadow> {
        let alpha = if self.dark { 0.60 } else { 0.22 };
        vec![BoxShadow {
            color: gpui::hsla(0.0, 0.0, 0.0, alpha),
            offset: point(px(0.), px(12.)),
            blur_radius: px(36.),
            spread_radius: px(0.),
            inset: false,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_family_is_the_first_wanted_one_that_is_listed_else_the_last() {
        const FAMILIES: &[&str] = &["A", "B", "C"];
        assert_eq!(choose(FAMILIES, &["C".into(), "B".into()]), "B");
        assert_eq!(choose(FAMILIES, &["Z".into()]), "C");
        assert_eq!(choose(FAMILIES, &[]), "C");
    }

    #[test]
    fn noir_is_default_dark_neutral_with_semantic_colors() {
        let t = Theme::build(0);
        assert_eq!(t.name, "noir");
        assert!(t.dark);
        assert_eq!(t.text_selection.s, 0.0, "neutral accent must keep text selection achromatic");
        assert!(t.ok.s > 0.3 && t.err.s > 0.3 && t.warn.s > 0.3, "semantic colors stay saturated");
    }

    /// `c` over the opaque `under`, as 0..=255 channels.
    fn flatten(c: Hsla, under: Rgb) -> Rgb {
        let c = gpui::Rgba::from(c);
        let m = |top: f32, below: u8| ((top * c.a + (below as f32 / 255.0) * (1.0 - c.a)) * 255.0).round() as u8;
        (m(c.r, under.0), m(c.g, under.1), m(c.b, under.2))
    }

    #[test]
    fn latte_pr_status_ink_holds_contrast_on_its_fills() {
        let t = Theme::build(PALETTES.iter().position(|(name, _)| *name == "catppuccin-latte").unwrap());
        let window = flatten(t.window, (0, 0, 0));
        for (ink, fill) in [(t.ok, t.ok_soft), (t.warn, t.fill_faint)] {
            let bg = flatten(fill, window);
            let ratio = contrast(flatten(ink, bg), bg);
            assert!(ratio >= 3.0, "status text contrast {ratio:.2}:1 < 3:1");
        }
    }

    /// WCAG contrast of every text role on every surface it sits on, in every palette: body text (`text`, `label`)
    /// 4.5:1, secondary, tertiary and disabled text 3:1, `on_selection` on the selection 4.5:1.
    #[test]
    fn text_roles_hold_their_contrast_on_the_surfaces_they_sit_on() {
        let mut low = Vec::new();
        for i in 0..PALETTES.len() {
            let t = Theme::build(i);
            let opaque = |c: Hsla| flatten(c, (0, 0, 0));
            let base = [
                ("window", opaque(t.window)),
                ("chrome", opaque(t.chrome)),
                ("sunk", opaque(t.sunk)),
                ("surface", opaque(t.surface)),
                ("well", opaque(t.well)),
                ("raised", opaque(t.raised)),
            ];
            let mut surfaces: Vec<(String, Rgb)> = base.iter().map(|(n, c)| (n.to_string(), *c)).collect();
            for (n, fill) in [("fill", t.fill), ("code_bg", t.code_bg), ("fill_faint", t.fill_faint)] {
                surfaces.push((format!("{n} on window"), flatten(fill, base[0].1)));
            }
            let roles = [
                ("text", t.text, 4.5),
                ("label", t.label, 4.5),
                ("secondary", t.secondary, 3.0),
                ("tertiary", t.tertiary, 3.0),
            ];
            for (surface, bg) in &surfaces {
                for (role, c, min) in roles {
                    let ratio = contrast(flatten(c, *bg), *bg);
                    if ratio < min {
                        low.push(format!("{}: {role} on {surface}: {ratio:.2}:1 < {min}:1", t.name));
                    }
                }
            }
            let sel = opaque(t.selection);
            let ratio = contrast(opaque(t.on_selection), sel);
            if ratio < 4.5 {
                low.push(format!("{}: on_selection on selection: {ratio:.2}:1 < 4.5:1", t.name));
            }
        }
        assert!(low.is_empty(), "text contrast below the minimum:\n{}", low.join("\n"));
    }
}
