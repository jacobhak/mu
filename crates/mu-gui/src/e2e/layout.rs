use super::*;
use crate::theme::metrics;
use gpui::{px, size};

// A fractional point of rounding at either edge is not a collision.
const SLACK: f32 = 0.5;

pub(super) fn assert_layout(app: &mut App, controls: &[&'static str], content: &[&'static str]) {
    for (width, height) in [(360., 640.), (1100., 760.)] {
        app.vcx.simulate_resize(size(px(width), px(height)));
        app.drain();
        let mut occupied: Vec<(&str, Bounds<Pixels>)> = Vec::new();
        for &name in controls.iter().chain(content) {
            let at = format!("{name} at {width}x{height}");
            let b = app.bounds(name).unwrap_or_else(|| panic!("{at}: missing"));
            assert!(b.size.width > px(0.) && b.size.height > px(0.), "{at}: no area {b:?}");
            assert!(
                b.left() >= px(-SLACK)
                    && b.top() >= px(-SLACK)
                    && b.right() <= px(width + SLACK)
                    && b.bottom() <= px(height + SLACK),
                "{at}: outside the window {b:?}"
            );
            if controls.contains(&name) {
                let min = px(metrics::CONTROL_H_SM - SLACK);
                assert!(b.size.width >= min && b.size.height >= min, "{at}: undersized control {b:?}");
            }
            for (other, prior) in &occupied {
                let across = prior.right().min(b.right()) - prior.left().max(b.left());
                let down = prior.bottom().min(b.bottom()) - prior.top().max(b.top());
                assert!(across <= px(SLACK) || down <= px(SLACK), "{at}: {b:?} overlaps {other} {prior:?}");
            }
            occupied.push((name, b));
        }
    }
}
