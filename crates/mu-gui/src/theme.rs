//! A mu palette resolved to the roles the views use. The palette gives the hues and the backgrounds; how those are
//! layered, how text steps down, and every size follow Apple's Human Interface Guidelines and the values AppKit
//! reports on macOS (see docs/design/gui-sketch-audit.md, "Derived from Apple").
use gpui::{BoxShadow, FontWeight, Hsla, point, px, rgb};
use std::collections::HashMap;

pub type Rgb = (u8, u8, u8);

/// The system UI font and a system monospace, so nothing is bundled.
#[cfg(target_os = "macos")]
pub const SANS: &str = ".SystemUIFont";
#[cfg(target_os = "macos")]
pub const MONO: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
pub const SANS: &str = "sans-serif";
#[cfg(not(target_os = "macos"))]
pub const MONO: &str = "monospace";

/// A text style: size and line height in points, and its weight.
#[derive(Clone, Copy, Debug)]
pub struct TextStyle {
    pub size: f32,
    pub line: f32,
    pub weight: FontWeight,
    /// The weight the HIG gives the style when emphasized.
    pub emphasized: FontWeight,
}

const fn style(size: f32, line: f32, weight: FontWeight, emphasized: FontWeight) -> TextStyle {
    TextStyle { size, line, weight, emphasized }
}

/// The HIG's macOS built-in text styles (typography#macOS-built-in-text-styles), the ones this UI uses.
pub mod ty {
    use super::{TextStyle, style};
    use gpui::FontWeight as W;
    pub const TITLE2: TextStyle = style(17., 22., W::NORMAL, W::BOLD);
    pub const TITLE3: TextStyle = style(15., 20., W::NORMAL, W::SEMIBOLD);
    pub const HEADLINE: TextStyle = style(13., 16., W::BOLD, W::BLACK);
    pub const BODY: TextStyle = style(13., 16., W::NORMAL, W::SEMIBOLD);
    pub const CALLOUT: TextStyle = style(12., 15., W::NORMAL, W::SEMIBOLD);
    pub const SUBHEADLINE: TextStyle = style(11., 14., W::NORMAL, W::SEMIBOLD);
    /// Code: the user fixed-pitch font (the HIG's "Monospaced document text"), whose default size AppKit reports as
    /// 11; its line height is the 11 pt style's (Subheadline).
    pub const CODE: TextStyle = style(11., 14., W::NORMAL, W::BOLD);
}

/// Spacing, heights and radii, each from AppKit's defaults or the HIG. Nothing else is used.
pub mod metrics {
    /// `NSGridView` row and column spacing: between an icon and its text, and inside a row.
    pub const GRID: f32 = 6.0;
    /// `NSStackView` spacing: between siblings in a row or a column.
    pub const STACK: f32 = 8.0;
    /// `NSTableView` intercell spacing: between table columns.
    pub const COLUMN: f32 = 17.0;
    /// `NSOutlineView` indentation per level.
    pub const INDENT: f32 = 12.0;
    /// Padding around an element with a bezel (HIG accessibility#Mobility): inside cards, the dock, the composer
    /// and overlays, and the inset of a tile's content.
    pub const PAD: f32 = 12.0;
    /// Padding around an element without one (same source).
    pub const PAD_WIDE: f32 = 24.0;
    /// `NSTableView` and source-list row height.
    pub const ROW_H: f32 = 24.0;
    /// `NSButton` heights for the regular and small control sizes.
    pub const CONTROL_H: f32 = 24.0;
    pub const CONTROL_H_SM: f32 = 20.0;
    /// A rounded `NSTextField`'s corner radius, measured: controls, rows, chips, code boxes.
    pub const RADIUS: f32 = 6.0;
    /// The window's title bar height on this macOS, measured; the tab bar sits in it, after the window controls.
    pub const TITLE_BAR_H: f32 = 32.0;
    /// Where the window controls end, measured, so the tabs start after them.
    pub const TRAFFIC_LIGHTS_W: f32 = 76.0;
    /// The split view's divider (HIG split-views#macOS).
    pub const DIVIDER: f32 = 1.0;
    pub const STATUS_BAR_H: f32 = ROW_H;
    pub const LEFT_BAR_W: f32 = 260.0;
    pub const RIGHT_BAR_W: f32 = 300.0;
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

fn contrast(a: Rgb, b: Rgb) -> f64 {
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
    label: 0.847,
    secondary: 0.549,
    tertiary: 0.247,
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
    /// `quaternarySystemFill`: hover. Nothing hovers until Phase 6 wires the controls.
    #[allow(dead_code)]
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
    #[allow(dead_code)]
    pub text_selection_unfocused: Hsla,

    // Hue carries state and interaction only.
    pub accent: Hsla,
    pub ok: Hsla,
    pub warn: Hsla,
    pub err: Hsla,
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
            label: alpha(ink, s.label),
            secondary: alpha(ink, s.secondary),
            tertiary: alpha(ink, s.tertiary),
            separator: alpha(ink, s.separator),
            fill: alpha(ink, s.fill),
            fill_faint: alpha(ink, s.fill_faint),
            selection: h(accent),
            on_selection: h(on_selection),
            selection_unfocused: alpha(ink, s.unemphasized),
            focus_ring: h(over(bg, accent, 0.55)),
            text_selection: {
                let hue = hsla(accent).h;
                if dark { gpui::hsla(hue, 0.38, 0.40, 1.0) } else { gpui::hsla(hue, 1.0, 0.85, 1.0) }
            },
            text_selection_unfocused: alpha(ink, s.unemphasized),
            accent: h(accent),
            ok: h(green),
            warn: h(pal.get("yellow")),
            err: h(red),
            add_line: alpha(green, s.fill),
            add_span: alpha(green, s.tertiary),
            del_line: alpha(red, s.fill),
            del_span: alpha(red, s.tertiary),
            syn_keyword: h(pal.get("magenta")),
            syn_string: h(green),
            syn_number: h(pal.get("orange")),
            syn_comment: alpha(ink, s.secondary),
            window: h(bg),
            chrome: h(over(bg, ink, s.under_page)),
            sunk: h(pal.get("dark_background")),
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
