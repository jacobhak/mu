//! The bundled palettes the app can draw with; the app derives its surfaces and text steps from them.

use mu_front::palette::Palette;

/// Colours as `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ThemeColors {
    pub background: u32,
    pub sunk: u32,
    pub raised: u32,
    pub ink: u32,
    pub accent: u32,
    pub red: u32,
    pub orange: u32,
    pub yellow: u32,
    pub green: u32,
    pub magenta: u32,
    pub cyan: u32,
}

#[uniffi::export]
pub fn tokyo_night_colors() -> ThemeColors {
    let palette = Palette::bundled_default();
    let color = |key| palette.color(key).map_or(0, |(r, g, b)| u32::from_be_bytes([0, r, g, b]));
    ThemeColors {
        background: color("background"),
        sunk: color("dark_background"),
        raised: color("lighter_background"),
        ink: color("bright_foreground"),
        accent: color("accent"),
        red: color("red"),
        orange: color("orange"),
        yellow: color("yellow"),
        green: color("green"),
        magenta: color("magenta"),
        cyan: color("cyan"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokyo_night_has_every_color() {
        let c = tokyo_night_colors();
        assert_eq!((c.background, c.ink, c.accent), (0x1a1b26, 0xc0caf5, 0x7aa2f7));
        let all = [c.sunk, c.raised, c.red, c.orange, c.yellow, c.green, c.magenta, c.cyan];
        assert!(all.iter().all(|v| *v != 0), "{c:?}");
    }
}
