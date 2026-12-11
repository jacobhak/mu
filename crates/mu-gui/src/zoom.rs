//! The app's zoom, `[gui] zoom`: views write every size in points at 100% through `pt`, a length in rems, so a
//! window's rem size scales all of it. Code that measures or paints in pixels scales by `factor`.
use gpui::{App, Global, Pixels, Rems, Window, px, rems};

/// GPUI's default rem size, the rem at 100%.
const BASE_REM: f32 = 16.0;
pub const MIN: u16 = 50;
pub const MAX: u16 = 300;
const STEP: u16 = 10;
pub const DEFAULT: u16 = 100;

/// `n` points at 100%.
pub fn pt(n: f32) -> Rems {
    rems(n / BASE_REM)
}

/// How many pixels a point is in `window`.
pub fn factor(window: &Window) -> f32 {
    f32::from(window.rem_size()) / BASE_REM
}

/// `n` points in `window`'s pixels.
pub fn px_in(window: &Window, n: f32) -> Pixels {
    px(n * factor(window))
}

/// The next step in (`in_ = true`) or out from `percent`: a multiple of `STEP`, within `MIN..=MAX`.
pub fn step(percent: u16, in_: bool) -> u16 {
    let p = percent.clamp(MIN, MAX);
    let next = if in_ { (p / STEP + 1) * STEP } else { p.div_ceil(STEP).saturating_sub(1) * STEP };
    next.clamp(MIN, MAX)
}

struct Zoom(u16);

impl Global for Zoom {}

/// The zoom in effect, in percent.
pub fn current(cx: &App) -> u16 {
    cx.try_global::<Zoom>().map_or(DEFAULT, |z| z.0)
}

/// `n` points at the zoom in effect, in pixels: for sizes fixed before a window draws, such as its bounds.
pub fn px_now(cx: &App, n: f32) -> Pixels {
    px(n * f32::from(current(cx)) / 100.0)
}

fn rem(percent: u16) -> Pixels {
    px(BASE_REM * f32::from(percent) / 100.0)
}

/// Gives a window that has no gpui-component `Root` the zoom in effect. A `Root` sets its window's rem from the
/// component theme's `font_size` each frame, which `set` keeps at the zoom.
pub fn apply(window: &mut Window, cx: &App) {
    window.set_rem_size(rem(current(cx)));
}

/// Zooms every window to `percent`, kept within `MIN..=MAX`. Deferred, as a caller inside a window's update could
/// not update that window again.
pub fn set(cx: &mut App, percent: u16) {
    let p = percent.clamp(MIN, MAX);
    if cx.try_global::<Zoom>().is_some_and(|z| z.0 == p) {
        return;
    }
    cx.set_global(Zoom(p));
    if cx.has_global::<gpui_component::Theme>() {
        gpui_component::Theme::global_mut(cx).font_size = rem(p);
    }
    cx.defer(|cx| {
        for w in cx.windows() {
            // A window that closed meanwhile has nothing to zoom.
            crate::ux::best_effort(w.update(cx, |_, window, cx| apply(window, cx)));
        }
        // gate: allow(whole-window-redraw) a zoom changes every size, so every cached region is laid out again
        cx.refresh_windows();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_lands_on_the_next_multiple_of_ten_within_the_bounds() {
        assert_eq!((step(100, true), step(100, false)), (110, 90));
        assert_eq!((step(125, true), step(125, false)), (130, 120));
        assert_eq!((step(MAX, true), step(MIN, false)), (MAX, MIN));
        assert_eq!((step(20, true), step(1000, false)), (60, 290));
    }
}
