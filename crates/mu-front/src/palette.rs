//! Palettes (bundled, a `colors.toml` file, omarchy's, or the terminal's own answers) and the
//! neutral colour each style role resolves to.
use crate::style::Role;
use std::collections::HashMap;
use std::path::PathBuf;

pub type Rgb = (u8, u8, u8);

/// What a terminal answers to OSC 10/11/17/4 queries.
#[derive(Default, Debug, PartialEq)]
pub struct Answers {
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub selection: Option<Rgb>,
    pub slots: [Option<Rgb>; 16],
}

pub const PALETTES: &[(&str, &str)] = &[
    ("catppuccin", include_str!("palettes/catppuccin.toml")),
    ("catppuccin-latte", include_str!("palettes/catppuccin-latte.toml")),
    ("ethereal", include_str!("palettes/ethereal.toml")),
    ("everforest", include_str!("palettes/everforest.toml")),
    ("flexoki-light", include_str!("palettes/flexoki-light.toml")),
    ("gruvbox", include_str!("palettes/gruvbox.toml")),
    ("hackerman", include_str!("palettes/hackerman.toml")),
    ("jade-horse", include_str!("palettes/jade-horse.toml")),
    ("kanagawa", include_str!("palettes/kanagawa.toml")),
    ("last-horizon", include_str!("palettes/last-horizon.toml")),
    ("lumon", include_str!("palettes/lumon.toml")),
    ("lupine", include_str!("palettes/lupine.toml")),
    ("matte-black", include_str!("palettes/matte-black.toml")),
    ("miasma", include_str!("palettes/miasma.toml")),
    ("noir", include_str!("palettes/noir.toml")),
    ("nord", include_str!("palettes/nord.toml")),
    ("retro-82", include_str!("palettes/retro-82.toml")),
    ("ristretto", include_str!("palettes/ristretto.toml")),
    ("rose-pine", include_str!("palettes/rose-pine.toml")),
    ("solitude", include_str!("palettes/solitude.toml")),
    ("starship", include_str!("palettes/starship.toml")),
    ("tokyo-night", include_str!("palettes/tokyo-night.toml")),
    ("vantablack", include_str!("palettes/vantablack.toml")),
    ("white", include_str!("palettes/white.toml")),
];

#[derive(Clone, Copy)]
enum Fb {
    Slot(u8),
    Dim,
    None,
}

#[derive(Clone, Copy)]
enum Def {
    Key(&'static str, Fb),
    Mix(&'static str, &'static str, u8, Fb),
}

use Def::{Key, Mix};
use Fb::{Dim, None as No, Slot};

/// Indexed by `Role as usize`. `"accent"` is the configured accent, not a palette key.
const DEFS: [Def; Role::COUNT] = [
    Key("bright_foreground", Slot(15)),
    Mix("foreground", "background", 35, Dim),
    Key("dark_foreground", Slot(8)),
    Key("dark_foreground", Slot(8)),
    Mix("background", "foreground", 22, Slot(8)),
    Mix("background", "foreground", 13, Slot(8)),
    Key("dark_background", No),
    Key("selection", Slot(8)),
    Key("accent", Slot(4)),
    Mix("background", "accent", 55, Slot(4)),
    Key("green", Slot(2)),
    Key("yellow", Slot(3)),
    Key("red", Slot(1)),
    Mix("background", "red", 55, Slot(1)),
    Mix("cyan", "bright_foreground", 40, Slot(6)),
    Key("magenta", Slot(5)),
    Key("magenta", Slot(5)),
    Key("blue", Slot(4)),
    Key("green", Slot(2)),
    Key("orange", Slot(11)),
    Key("bright_cyan", Slot(14)),
    Key("dark_foreground", Slot(8)),
    Mix("foreground", "background", 20, No),
    // The content roles, each as the colour its content has always had (see `Role`).
    Key("accent", Slot(4)),                        // Command: Accent
    Key("bright_foreground", Slot(15)),            // Code: Strong
    Mix("cyan", "bright_foreground", 40, Slot(6)), // Link: Literal
    Key("magenta", Slot(5)),                       // Heading: Tool
    Mix("cyan", "bright_foreground", 40, Slot(6)), // Marker: Literal
    Key("bright_cyan", Slot(14)),                  // Cost: SynType
    Key("green", Slot(2)),                         // Added: Ok
    Key("red", Slot(1)),                           // Removed: Err
    Key("green", Slot(2)),                         // AddedSpan: Ok
    Key("red", Slot(1)),                           // RemovedSpan: Err
    Mix("background", "foreground", 22, Slot(8)),  // Border: Line
    Key("magenta", Slot(5)),                       // Merged: Tool
];

/// Palette keys the terminal answers by slot. `muted` (slot 8) is read but not emitted by slot:
/// many terminal themes make it too dark for text, so `dark_foreground` is derived instead.
const SLOTS: &[(&str, u8)] = &[
    ("red", 1),
    ("green", 2),
    ("yellow", 3),
    ("blue", 4),
    ("magenta", 5),
    ("cyan", 6),
    ("foreground", 7),
    ("muted", 8),
    ("bright_red", 9),
    ("bright_green", 10),
    ("bright_yellow", 11),
    ("bright_blue", 12),
    ("bright_magenta", 13),
    ("bright_cyan", 14),
    ("bright_foreground", 15),
    ("orange", 11),
    ("accent", 4),
];

/// Text below this contrast with the background is hard to read; `dark_foreground` is lifted to it.
const FAINT_MIN_CONTRAST: f64 = 2.4;

fn slot_of(key: &str) -> Option<u8> {
    SLOTS.iter().find(|(k, _)| *k == key).map(|(_, n)| *n)
}

#[derive(Default)]
pub struct Palette {
    rgb: HashMap<String, Rgb>,
    by_slot: bool,
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((p(0)?, p(2)?, p(4)?))
}

impl Palette {
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let t: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut rgb: HashMap<String, Rgb> = HashMap::new();
        for (k, v) in &t {
            if let Some(c) = v.as_str().and_then(parse_hex) {
                rgb.insert(k.clone(), c);
            }
        }
        for (to, from) in [
            ("muted", "dark_foreground"),
            ("dark_foreground", "muted"),
            ("bright_foreground", "foreground"),
            ("selection", "selection_background"),
            ("orange", "yellow"),
        ] {
            if !rgb.contains_key(to)
                && let Some(c) = rgb.get(from).copied()
            {
                rgb.insert(to.into(), c);
            }
        }
        for k in ["background", "foreground"] {
            if !rgb.contains_key(k) {
                return Err(format!("missing {k}"));
            }
        }
        Ok(Self { rgb, by_slot: false }.completed())
    }

    pub fn from_answers(a: &Answers) -> Self {
        let mut rgb = HashMap::new();
        let mut put = |k: &str, v: Option<Rgb>| {
            if let Some(c) = v {
                rgb.insert(k.to_string(), c);
            }
        };
        put("foreground", a.fg);
        put("background", a.bg);
        put("selection", a.selection);
        put("dark_foreground", a.slots[8]);
        for (k, n) in SLOTS {
            if *k != "foreground" && *k != "accent" {
                put(k, a.slots[*n as usize]);
            }
        }
        Self { rgb, by_slot: true }.completed()
    }

    /// The bundled palette `name`.
    pub fn bundled(name: &str) -> Option<Result<Self, String>> {
        PALETTES.iter().find(|(k, _)| *k == name).map(|(_, text)| Self::from_toml(text))
    }

    /// The bundled tokyo-night; an empty palette if it ever failed to parse.
    pub fn bundled_default() -> Self {
        Self::bundled("tokyo-night").and_then(Result::ok).unwrap_or_default()
    }

    pub fn color(&self, key: &str) -> Option<Rgb> {
        self.rgb.get(key).copied()
    }

    pub fn has(&self, key: &str) -> bool {
        self.rgb.contains_key(key)
    }

    pub fn is_empty(&self) -> bool {
        self.rgb.is_empty()
    }

    /// Whether the background is darker than the text; `None` without both.
    pub fn is_dark(&self) -> Option<bool> {
        Some(luminance(*self.rgb.get("background")?) < luminance(*self.rgb.get("foreground")?))
    }

    /// Fills what the theme needs and the source may lack: a recessed `dark_background` (darker on
    /// dark themes, a step toward the text on light ones) and a `dark_foreground` that is legible.
    fn completed(mut self) -> Self {
        let (Some(bg), Some(fg)) = (self.rgb.get("background").copied(), self.rgb.get("foreground").copied()) else {
            return self;
        };
        let dark = luminance(bg) < luminance(fg);
        self.rgb
            .entry("dark_background".into())
            .or_insert_with(|| if dark { mix(bg, (0, 0, 0), 22) } else { mix(bg, fg, 6) });
        let lifted = mix(fg, bg, 55);
        let faint = self.rgb.get("dark_foreground").copied();
        if faint.is_none_or(|c| contrast(c, bg) < FAINT_MIN_CONTRAST && contrast(lifted, bg) > contrast(c, bg)) {
            self.rgb.insert("dark_foreground".into(), lifted);
        }
        self
    }
}

/// WCAG relative luminance.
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

fn mix(a: Rgb, b: Rgb, p: u8) -> Rgb {
    let m = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * p as f64 / 100.0).round().clamp(0.0, 255.0) as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

pub fn omarchy_file() -> PathBuf {
    mu_common::paths::home().join(".local/state/omarchy/current/theme/colors.toml")
}

/// The theme file `name` names: the profile's own, else the shared one (which need not exist).
pub fn user_theme(home: &mu_common::paths::Home, name: &str) -> PathBuf {
    let dirs = home.theme_dirs();
    let file = |d: &PathBuf| d.join(format!("{name}.toml"));
    dirs.iter().map(file).find(|p| p.exists()).unwrap_or_else(|| file(&dirs[dirs.len() - 1]))
}

/// Loads the palette `source` names. `probe` asks the terminal and runs only for `terminal`.
pub fn load_palette(
    home: &mu_common::paths::Home,
    source: &str,
    probe: impl FnOnce() -> Answers,
) -> Result<Palette, String> {
    let err = |e: String| format!("theme: {source}: {e}");
    let file = |p: &std::path::Path| -> Result<Palette, String> {
        let text = std::fs::read_to_string(p).map_err(|e| err(format!("{}: {e}", p.display())))?;
        Palette::from_toml(&text).map_err(err)
    };
    if source == "terminal" {
        return Ok(Palette::from_answers(&probe()));
    }
    if source == "omarchy" {
        return file(&omarchy_file());
    }
    if source.contains('/') || source.ends_with(".toml") {
        let p = mu_common::paths::expand_tilde(source, &mu_common::paths::home()).unwrap_or_else(|| source.into());
        return file(&p);
    }
    let user = user_theme(home, source);
    if user.exists() {
        return file(&user);
    }
    match Palette::bundled(source) {
        Some(p) => p.map_err(err),
        None => Err(err("unknown palette".into())),
    }
}

/// A colour no terminal has been asked about: a true colour or one of the terminal's own 256 slots.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paint {
    Rgb(u8, u8, u8),
    Ansi(u8),
}

/// Every role's colour from a palette. A role without one draws in the terminal's default colour;
/// `dim` marks the roles that do so as SGR dim (the fallback for a muted text colour).
pub struct Paints {
    paint: [Option<Paint>; Role::COUNT],
    dim: [bool; Role::COUNT],
}

struct Accent {
    key: Option<String>,
    rgb: Option<Rgb>,
    slot: u8,
}

impl Paints {
    /// Without `truecolor` every role takes its 256-colour slot (or none). Warnings name a bad accent.
    pub fn build(pal: &Palette, accent: Option<&str>, truecolor: bool) -> (Self, Vec<String>) {
        let mut warnings = vec![];
        let known = |k: &str| pal.rgb.contains_key(k) || slot_of(k).is_some();
        let default_key = if !pal.by_slot && pal.rgb.contains_key("accent") { "accent" } else { "blue" };
        let acc = match accent {
            Some(v) => match parse_hex(v) {
                Some(c) => Accent { key: None, rgb: Some(c), slot: 4 },
                None if known(v) => Accent { key: Some(v.into()), rgb: None, slot: slot_of(v).unwrap_or(4) },
                None => {
                    warnings.push(format!("theme: accent {v} is not a palette key or #rrggbb"));
                    Accent { key: Some(default_key.into()), rgb: None, slot: slot_of(default_key).unwrap_or(4) }
                }
            },
            None => Accent { key: Some(default_key.into()), rgb: None, slot: slot_of(default_key).unwrap_or(4) },
        };
        let lookup = |k: &str| -> Option<Rgb> {
            if k == "accent" {
                return acc.rgb.or_else(|| {
                    let key = acc.key.as_deref()?;
                    pal.rgb
                        .get(key)
                        .copied()
                        .or_else(|| if key == "accent" { pal.rgb.get("blue").copied() } else { None })
                });
            }
            pal.rgb.get(k).copied()
        };
        let mut paint = [None; Role::COUNT];
        let mut dim = [false; Role::COUNT];
        for (i, def) in DEFS.iter().enumerate() {
            let fb = |f: Fb, accent_slot: bool| match f {
                Slot(n) => Some(Paint::Ansi(if accent_slot { acc.slot } else { n })),
                _ => None,
            };
            let is_accent = matches!(def, Key("accent", _) | Mix(_, "accent", _, _));
            let (fallback, c) = match *def {
                Key(k, f) => {
                    let slot = if k == "accent" { acc.key.as_deref().and_then(slot_of) } else { slot_of(k) };
                    let c = if !truecolor {
                        None
                    } else {
                        match (pal.by_slot, slot) {
                            (true, Some(n)) => Some(Paint::Ansi(n)),
                            _ => lookup(k).map(|(r, g, b)| Paint::Rgb(r, g, b)),
                        }
                    };
                    (f, c)
                }
                Mix(a, b, p, f) => {
                    let c = if !truecolor {
                        None
                    } else {
                        match (lookup(a), lookup(b)) {
                            (Some(x), Some(y)) => {
                                let (r, g, b) = mix(x, y, p);
                                Some(Paint::Rgb(r, g, b))
                            }
                            _ => None,
                        }
                    };
                    (f, c)
                }
            };
            let used_fallback = c.is_none();
            paint[i] = c.or_else(|| fb(fallback, is_accent));
            dim[i] = used_fallback && matches!(fallback, Dim);
        }
        (Self { paint, dim }, warnings)
    }

    /// `None` means the terminal default.
    pub fn paint(&self, r: Role) -> Option<Paint> {
        self.paint[r as usize]
    }

    pub fn dim(&self, r: Role) -> bool {
        self.dim[r as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokyo() -> Palette {
        Palette::bundled("tokyo-night").unwrap().unwrap()
    }

    #[test]
    fn the_themes_a_pi_import_picks_exist() {
        let tone = |n: &str| Palette::bundled(n).and_then(Result::ok).and_then(|p| p.is_dark());
        assert_eq!((tone("tokyo-night"), tone("catppuccin-latte")), (Some(true), Some(false)));
    }

    #[test]
    fn every_bundled_palette_loads_and_resolves_every_role() {
        for (name, _) in PALETTES {
            let p = Palette::bundled(name).unwrap().unwrap_or_else(|e| panic!("{name}: {e}"));
            let (t, w) = Paints::build(&p, None, true);
            assert!(w.is_empty(), "{name}");
            for (role, paint) in t.paint.iter().enumerate() {
                assert!(paint.is_some(), "{name}: role {role}");
            }
        }
    }

    #[test]
    fn the_content_roles_start_as_the_colours_their_content_always_had() {
        let same = [
            (Role::Command, Role::Accent),
            (Role::Code, Role::Strong),
            (Role::Link, Role::Literal),
            (Role::Marker, Role::Literal),
            (Role::Heading, Role::Tool),
            (Role::Cost, Role::SynType),
            (Role::Added, Role::Ok),
            (Role::AddedSpan, Role::Ok),
            (Role::Removed, Role::Err),
            (Role::RemovedSpan, Role::Err),
            (Role::Border, Role::Line),
            (Role::Merged, Role::Tool),
        ];
        for (name, _) in PALETTES {
            let p = Palette::bundled(name).unwrap().unwrap();
            for truecolor in [true, false] {
                let (t, _) = Paints::build(&p, None, truecolor);
                for (new, old) in same {
                    assert_eq!((t.paint(new), t.dim(new)), (t.paint(old), t.dim(old)), "{name} {new:?}");
                }
            }
        }
    }

    #[test]
    fn truecolor_and_256_colour_tiers() {
        let (t, w) = Paints::build(&tokyo(), None, true);
        assert!(w.is_empty());
        assert_eq!(t.paint(Role::Accent), Some(Paint::Rgb(0x7a, 0xa2, 0xf7)));
        assert!(!t.dim(Role::Muted));
        let (t, _) = Paints::build(&tokyo(), None, false);
        assert_eq!(
            (t.paint(Role::Strong), t.paint(Role::Muted), t.paint(Role::Surface)),
            (Some(Paint::Ansi(15)), None, None)
        );
        assert!(t.dim(Role::Muted));
    }

    #[test]
    fn accent_key_hex_and_invalid() {
        let p = tokyo();
        assert_eq!(Paints::build(&p, Some("magenta"), true).0.paint(Role::Accent), Some(Paint::Rgb(0xad, 0x8e, 0xe6)));
        assert_eq!(Paints::build(&p, Some("magenta"), false).0.paint(Role::Accent), Some(Paint::Ansi(5)));
        assert_eq!(Paints::build(&p, Some("#112233"), true).0.paint(Role::Accent), Some(Paint::Rgb(0x11, 0x22, 0x33)));
        let (t, w) = Paints::build(&p, Some("bogus"), true);
        assert_eq!(w, vec!["theme: accent bogus is not a palette key or #rrggbb"]);
        assert_eq!(t.paint(Role::Accent), Some(Paint::Rgb(0x7a, 0xa2, 0xf7)));
    }

    #[test]
    fn a_terminal_that_answers_by_slot_gets_its_slots() {
        let mut a = Answers { fg: Some((169, 177, 214)), bg: Some((26, 27, 38)), ..Default::default() };
        for (i, s) in a.slots.iter_mut().enumerate() {
            *s = Some((i as u8 * 10, 100, 50));
        }
        let (t, _) = Paints::build(&Palette::from_answers(&a), None, true);
        assert_eq!((t.paint(Role::Ok), t.paint(Role::Accent)), (Some(Paint::Ansi(2)), Some(Paint::Ansi(4))));
        assert!(matches!(t.paint(Role::Surface), Some(Paint::Rgb(..))));
    }

    #[test]
    fn bad_sources_are_errors_and_names_do_not_probe() {
        let never = || -> Answers { panic!("a name lookup must not probe the terminal") };
        let home = mu_common::paths::Home::from_env();
        let err = load_palette(&home, "no-such-palette", never).err().expect("unknown palette is an error");
        assert!(err.contains("unknown palette"));
        assert!(load_palette(&home, "/nonexistent/colors.toml", never).is_err());
        assert!(Palette::from_toml("foreground = \"#ffffff\"").is_err());
        assert!(load_palette(&home, "tokyo-night", never).is_ok());
        assert!(load_palette(&home, "terminal", Answers::default).is_ok());
    }

    #[test]
    fn the_default_palette_is_tokyo_night() {
        let colors = |p: &Palette| Paints::build(p, None, true).0.paint;
        assert_eq!(colors(&Palette::bundled_default()), colors(&tokyo()));
    }
}
