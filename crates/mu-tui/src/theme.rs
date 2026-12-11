//! Semantic colour roles derived from a palette: the terminal's own (OSC probe) or an omarchy-style `colors.toml`.
use crate::term::probe;
use crossterm::style::{Attribute, Color, ContentStyle};
use mu_base::config::{Cards, MuTheme};
use mu_common::paths::Home;
use mu_front::palette::{PALETTES, Paint, Paints, Palette, omarchy_file, user_theme};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::Duration;

pub use mu_front::style::Role;

fn load_palette(source: &str) -> Result<Palette, String> {
    mu_front::palette::load_palette(&Home::from_env(), source, || probe::query(Duration::from_millis(1000)))
}

/// Where a theme in the picker comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Bundled,
    /// A file in `~/.mu/themes`.
    Custom,
    /// The terminal's own colours.
    Terminal,
    /// omarchy's current theme.
    Omarchy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// What `[theme] source` and `--theme` take.
    pub name: String,
    pub origin: Origin,
    /// Whether the background is darker than the text; `None` when it is not known without a probe.
    pub dark: Option<bool>,
}

fn is_dark(p: &Palette) -> Option<bool> {
    p.is_dark()
}

/// The themes a user can pick: bundled and `~/.mu/themes/*.toml` (and the profile's own `themes/`) by name (a
/// file shadows a bundled palette of the same name, a profile's a shared file), then `terminal`, then
/// `omarchy` when its colours file exists.
pub fn available() -> Vec<Entry> {
    let mut named: std::collections::BTreeMap<String, Entry> = PALETTES
        .iter()
        .map(|(name, text)| {
            let dark = Palette::from_toml(text).ok().as_ref().and_then(is_dark);
            (name.to_string(), Entry { name: name.to_string(), origin: Origin::Bundled, dark })
        })
        .collect();
    // Shared first, so a profile's file of the same name replaces it.
    for dir in mu_common::paths::theme_dirs().iter().rev() {
        let Ok(dir) = std::fs::read_dir(dir) else { continue };
        for f in dir.flatten() {
            let p = f.path();
            let (Some(name), true) =
                (p.file_stem().and_then(|s| s.to_str()), p.extension().is_some_and(|e| e == "toml"))
            else {
                continue;
            };
            let dark =
                std::fs::read_to_string(&p).ok().and_then(|t| Palette::from_toml(&t).ok()).as_ref().and_then(is_dark);
            named.insert(name.to_string(), Entry { name: name.to_string(), origin: Origin::Custom, dark });
        }
    }
    let mut out: Vec<Entry> = named.into_values().collect();
    out.push(Entry { name: "terminal".into(), origin: Origin::Terminal, dark: None });
    if let Some(dark) =
        std::fs::read_to_string(omarchy_file()).ok().and_then(|t| Palette::from_toml(&t).ok()).map(|p| is_dark(&p))
    {
        out.push(Entry { name: "omarchy".into(), origin: Origin::Omarchy, dark });
    }
    out
}

pub fn truecolor_terminal() -> bool {
    let v = |k: &str| std::env::var(k).unwrap_or_default().to_lowercase();
    let ct = v("COLORTERM");
    ct.contains("truecolor")
        || ct.contains("24bit")
        || v("TERM").contains("direct")
        || std::env::var_os("WT_SESSION").is_some()
}

pub struct Theme {
    paints: Paints,
    cards: Cards,
}

/// The active theme and the source it came from. A theme is leaked when built (a few hundred
/// bytes) so that `get` can hand out `&'static Theme`; a switch replaces the reference, and the
/// ones that can be reused are kept in `CACHED`.
static CURRENT: RwLock<Option<Active>> = RwLock::new(None);
static CACHED: Mutex<Vec<Active>> = Mutex::new(Vec::new());
/// The `[theme]` accent and card style, which a switch keeps.
static OPTIONS: Mutex<Option<(Option<String>, Cards)>> = Mutex::new(None);
/// `init` ran. Reading the theme earlier would pin the bundled default for the whole run.
static INIT_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A theme with the source it was built from.
#[derive(Clone)]
pub struct Active {
    source: String,
    theme: &'static Theme,
}

impl Active {
    pub fn source(&self) -> &str {
        &self.source
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn bundled_default() -> Palette {
    Palette::bundled_default()
}

/// The active theme; bundled tokyo-night, truecolor, outline cards before `init` (tests only).
pub fn get() -> &'static Theme {
    debug_assert!(
        cfg!(test) || INIT_DONE.load(std::sync::atomic::Ordering::Relaxed),
        "theme::get() called before theme::init()"
    );
    if let Some(a) = &*CURRENT.read().unwrap_or_else(PoisonError::into_inner) {
        return a.theme;
    }
    let mut cur = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
    let a = cur.get_or_insert_with(|| Active {
        source: "tokyo-night".into(),
        theme: Box::leak(Box::new(Theme::build(&bundled_default(), None, true, Cards::Outline).0)),
    });
    a.theme
}

/// The theme in use, to put back with `restore`.
pub fn active() -> Active {
    get();
    CURRENT.read().unwrap_or_else(PoisonError::into_inner).clone().expect("get installed a theme")
}

pub fn restore(a: &Active) {
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(a.clone());
}

/// What a source costs to build again: the bundled palettes and the terminal's answer do not change
/// during a run, a file may.
fn cacheable(source: &str) -> bool {
    source == "terminal"
        || (PALETTES.iter().any(|(k, _)| *k == source) && !user_theme(&Home::from_env(), source).exists())
}

fn install(source: &str, theme: Theme) -> Active {
    let a = Active { source: source.to_string(), theme: Box::leak(Box::new(theme)) };
    if cacheable(source) {
        lock(&CACHED).push(a.clone());
    }
    restore(&a);
    a
}

/// Loads the configured palette (probing the terminal if asked) and installs the theme. Returns warnings.
pub fn init(cfg: &MuTheme) -> Vec<String> {
    let mut warnings = vec![];
    let (pal, source) = match load_palette(&cfg.source) {
        Ok(p) => (p, cfg.source.as_str()),
        Err(e) => {
            // A bad name or file falls back to the bundled default at once. Only `theme = "terminal"`
            // asks the terminal (and waits for its answer).
            warnings.push(format!("{e}; using the bundled tokyo-night palette"));
            (bundled_default(), "tokyo-night")
        }
    };
    *lock(&OPTIONS) = Some((cfg.accent.clone(), cfg.cards));
    let (t, w) = Theme::build(&pal, cfg.accent.as_deref(), truecolor_terminal(), cfg.cards);
    warnings.extend(w);
    INIT_DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    let read_early = CURRENT.read().unwrap_or_else(PoisonError::into_inner).is_some();
    install(source, t);
    if read_early {
        warnings
            .push("theme: it was read before it was configured, so the early reads used the bundled default".into());
    }
    warnings
}

/// Switches the running theme to `source`, with the accent and card style from the config. The
/// terminal's colours are read once at start-up: `terminal` can only be switched back to when it was
/// the theme then.
pub fn switch(source: &str) -> Result<(), String> {
    let cached = lock(&CACHED).iter().find(|a| a.source == source).cloned();
    if let Some(a) = cached {
        restore(&a);
        return Ok(());
    }
    if source == "terminal" {
        return Err("the terminal's colours are read at start-up".into());
    }
    let pal = load_palette(source)?;
    let (accent, cards) = lock(&OPTIONS).clone().unwrap_or((None, Cards::Filled));
    let (t, _) = Theme::build(&pal, accent.as_deref(), truecolor_terminal(), cards);
    install(source, t);
    Ok(())
}

fn color_of(p: Paint) -> Color {
    match p {
        Paint::Rgb(r, g, b) => Color::Rgb { r, g, b },
        Paint::Ansi(n) => Color::AnsiValue(n),
    }
}

impl Theme {
    pub fn build(pal: &Palette, accent: Option<&str>, truecolor: bool, cards: Cards) -> (Self, Vec<String>) {
        let (paints, warnings) = Paints::build(pal, accent, truecolor);
        (Self { paints, cards }, warnings)
    }

    /// `None` means the terminal default.
    pub fn color(&self, r: Role) -> Option<Color> {
        self.paints.paint(r).map(color_of)
    }

    pub fn fg(&self, r: Role) -> ContentStyle {
        self.apply(r, ContentStyle::default())
    }

    /// `s` with its foreground replaced by the role's, and Dim added where the role is SGR-dim.
    pub fn apply(&self, r: Role, mut s: ContentStyle) -> ContentStyle {
        s.foreground_color = self.color(r);
        if self.paints.dim(r) {
            s.attributes.set(Attribute::Dim);
        }
        s
    }

    pub fn cards(&self) -> Cards {
        self.cards
    }
}

#[cfg(test)]
mod snapshot;

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::palette::{Answers, parse_hex};

    /// The themes pi's `dark`, `light` and `system` import as (`mu_base::pi_import`).
    #[test]
    fn the_themes_a_pi_import_picks_exist() {
        let (dark, light) = (
            Palette::bundled("tokyo-night").map(|p| p.unwrap()),
            Palette::bundled("catppuccin-latte").map(|p| p.unwrap()),
        );
        assert_eq!((dark.as_ref().and_then(is_dark), light.as_ref().and_then(is_dark)), (Some(true), Some(false)));
        assert!(available().iter().any(|e| e.name == "terminal"));
    }

    fn tokyo() -> Palette {
        Palette::bundled("tokyo-night").unwrap().unwrap()
    }
    fn rgb(h: &str) -> Option<Color> {
        let (r, g, b) = parse_hex(h).unwrap();
        Some(Color::Rgb { r, g, b })
    }

    #[test]
    fn tokyo_night_truecolor_roles() {
        let (t, w) = Theme::build(&tokyo(), None, true, Cards::Outline);
        assert!(w.is_empty());
        assert_eq!(t.color(Role::Muted), rgb("#777d98"));
        assert_eq!(t.color(Role::Line), rgb("#393c4d"));
        assert_eq!(t.color(Role::Surface), rgb("#13141c"));
        assert_eq!(t.color(Role::Thinking), rgb("#565f89"));
        assert_eq!(t.color(Role::Tool), rgb("#ad8ee6"));
        assert_eq!(t.color(Role::Faint), rgb("#565f89"), "the palette's own dark_foreground is legible");
        assert_eq!(t.color(Role::AccentSoft), rgb("#4f6599"));
        assert_eq!(t.color(Role::Accent), rgb("#7aa2f7"));
        assert!(t.fg(Role::Muted).attributes.is_empty());
    }

    #[test]
    fn ansi_tier_uses_slots_and_dim() {
        let (t, _) = Theme::build(&tokyo(), None, false, Cards::Outline);
        assert_eq!(t.color(Role::Strong), Some(Color::AnsiValue(15)));
        assert_eq!(t.color(Role::Muted), None);
        assert!(t.fg(Role::Muted).attributes.has(Attribute::Dim));
        assert_eq!(t.color(Role::Surface), None);
        assert_eq!(t.color(Role::Accent), Some(Color::AnsiValue(4)));
        assert_eq!(t.color(Role::Thinking), Some(Color::AnsiValue(8)));
        assert_eq!(t.color(Role::Tool), Some(Color::AnsiValue(5)));
    }

    #[test]
    fn terminal_with_only_fg_bg() {
        let a = Answers { fg: Some((169, 177, 214)), bg: Some((26, 27, 38)), ..Default::default() };
        let (t, _) = Theme::build(&Palette::from_answers(&a), None, true, Cards::Outline);
        assert_eq!(t.color(Role::Ok), Some(Color::AnsiValue(2)));
        assert!(matches!(t.color(Role::Line), Some(Color::Rgb { .. })));
        assert_eq!(t.color(Role::AccentSoft), Some(Color::AnsiValue(4)));
        assert_eq!(t.color(Role::Surface), rgb("#14151e"), "derived: background toward black");
        assert_eq!(t.color(Role::Faint), rgb("#5a5f75"), "derived: foreground toward background");
    }

    #[test]
    fn terminal_faint_is_slot_8_only_when_legible() {
        let mut a = Answers { fg: Some((192, 202, 245)), bg: Some((26, 27, 38)), ..Default::default() };
        a.slots[8] = Some((0x41, 0x48, 0x68)); // Ghostty TokyoNight: 1.9:1 on the background
        let (t, _) = Theme::build(&Palette::from_answers(&a), None, true, Cards::Outline);
        assert!(t.color(Role::Faint) != rgb("#414868") && matches!(t.color(Role::Faint), Some(Color::Rgb { .. })));
        a.slots[8] = Some((0x73, 0x7a, 0xa2));
        let (t, _) = Theme::build(&Palette::from_answers(&a), None, true, Cards::Outline);
        assert_eq!(t.color(Role::Faint), rgb("#737aa2"));
    }

    #[test]
    fn terminal_with_all_slots() {
        let mut a = Answers { fg: Some((169, 177, 214)), bg: Some((26, 27, 38)), ..Default::default() };
        for (i, s) in a.slots.iter_mut().enumerate().take(16) {
            *s = Some((i as u8 * 10, 100, 50));
        }
        let (t, _) = Theme::build(&Palette::from_answers(&a), None, true, Cards::Outline);
        assert!(matches!(t.color(Role::Surface), Some(Color::Rgb { .. })));
        assert_eq!(t.color(Role::Ok), Some(Color::AnsiValue(2)));
        assert_eq!(t.color(Role::Accent), Some(Color::AnsiValue(4)));
    }

    #[test]
    fn every_bundled_palette_loads() {
        for (name, text) in PALETTES {
            let p = Palette::from_toml(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            let (t, w) = Theme::build(&p, None, true, Cards::Outline);
            assert!(w.is_empty(), "{name}");
            assert!(t.color(Role::Surface).is_some(), "{name}");
        }
    }

    #[test]
    fn bad_sources_are_errors() {
        assert!(load_palette("nope").is_err());
        assert!(Palette::from_toml("foreground = \"#ffffff\"").is_err());
        assert!(load_palette("/nonexistent/colors.toml").is_err());
    }

    #[test]
    fn accent_key_hex_and_invalid() {
        let p = tokyo();
        let (t, _) = Theme::build(&p, Some("magenta"), true, Cards::Outline);
        assert_eq!(t.color(Role::Accent), rgb("#ad8ee6"));
        let (t, _) = Theme::build(&p, Some("magenta"), false, Cards::Outline);
        assert_eq!(t.color(Role::Accent), Some(Color::AnsiValue(5)));
        let (t, _) = Theme::build(&p, Some("#112233"), true, Cards::Outline);
        assert_eq!(t.color(Role::Accent), rgb("#112233"));
        let (t, w) = Theme::build(&p, Some("bogus"), true, Cards::Outline);
        assert_eq!(w, vec!["theme: accent bogus is not a palette key or #rrggbb"]);
        assert_eq!(t.color(Role::Accent), rgb("#7aa2f7"));
    }

    #[test]
    fn an_unknown_palette_falls_back_without_probing_the_terminal() {
        let before = probe::QUERIES.with(|q| q.get());
        let err = load_palette("no-such-palette").err().expect("unknown palette is an error");
        assert!(err.contains("unknown palette"));
        assert_eq!(probe::QUERIES.with(|q| q.get()), before, "no terminal probe for a name lookup");
        assert!(!bundled_default().is_empty());
    }
}
