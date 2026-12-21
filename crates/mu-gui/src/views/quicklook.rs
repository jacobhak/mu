//! Window-wide image inspection. Pan is measured from the centre of the canvas in logical pixels.
use super::transcript::picture_file;
use super::{Icon, ViewCtx, icon, small, ui};
use crate::keys::Prim;
use crate::theme::{metrics, ty};
use crate::ux::{gone, press};
use crate::zoom::{pt, px_in};
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, Keystroke, MouseButton, Pixels, Point, Window, div, point, px};
use mu_front::block::ImageRef;
use std::{path::PathBuf, rc::Rc};

pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;
const BAR: f32 = metrics::CONTROL_H + 2. * metrics::GRID;
const STEP: f32 = 1.25;
type Pos = Point<Pixels>;

pub struct Viewer {
    title: String,
    label: String,
    file: Option<PathBuf>,
    dimensions: Option<(u32, u32)>,
    error: Option<String>,
    scale: Option<f32>,
    pan: Pos,
    drag: Option<Pos>,
}

#[derive(Clone, Copy)]
enum Zoom {
    Fit,
    Actual,
    By(f32),
}

struct Frame {
    centre: Pos,
    half: Pos,
    actual: Pos,
    fit: f32,
}

impl Frame {
    fn new((width, height): (u32, u32), window: &Window) -> Self {
        let size = window.viewport_size();
        let bar = px_in(window, BAR);
        let half = point(size.width, (size.height - bar).max(px_in(window, 1.))) * 0.5;
        let actual = point(px(width as f32), px(height as f32)) / window.scale_factor();
        let fit = 2. * (half.x / actual.x).min(half.y / actual.y);
        Self { centre: half + point(px(0.), bar), half, actual, fit }
    }

    fn constrain(&self, pan: Pos, scale: f32) -> Pos {
        let extra = self.actual * (scale * 0.5) - self.half;
        let limit = |p: Pixels, e: Pixels| {
            let e = e.max(Pixels::default());
            p.clamp(-e, e)
        };
        point(limit(pan.x, extra.x), limit(pan.y, extra.y))
    }
}

impl Viewer {
    pub fn new(img: ImageRef, n: usize, cx: &mut Context<Self>) -> Self {
        let file = picture_file(&img);
        let error = (img.held() && file.is_none()).then(|| "The image file is missing".into());
        Self::with_file(file, format!("Image {n}"), &img.mime, img.bytes, error, cx)
    }

    pub fn from_file(file: PathBuf, title: String, mime: &str, bytes: u64, cx: &mut Context<Self>) -> Self {
        Self::with_file(Some(file), title, mime, bytes, None, cx)
    }

    fn with_file(
        file: Option<PathBuf>,
        title: String,
        mime: &str,
        bytes: u64,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(path) = file.clone() {
            // Blob paths have no extension. Read only the header, off the UI thread.
            let read = crate::guard::spawn(cx.background_executor(), move || {
                image::ImageReader::open(path)?.with_guessed_format()?.into_dimensions()
            });
            cx.spawn(async move |this, cx| {
                let size = read.await;
                gone::update(&this, cx, |v, cx| {
                    match size {
                        Ok((w, h)) if w > 0 && h > 0 => v.dimensions = Some((w, h)),
                        Ok(_) => v.error = Some("This image has no pixels".into()),
                        Err(e) => v.error = Some(format!("Could not open this image: {e}")),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let format = mime.trim_start_matches("image/").to_uppercase();
        Self {
            title,
            label: format!("{format} · {}", mu_front::units::format_bytes(bytes)),
            error,
            file,
            dimensions: None,
            scale: None,
            pan: Pos::default(),
            drag: None,
        }
    }

    fn zoom(&mut self, action: Zoom, at: Option<Pos>, window: &Window, cx: &mut Context<Self>) {
        let Some(size) = self.dimensions else { return };
        let frame = Frame::new(size, window);
        let old = self.scale.unwrap_or(frame.fit);
        let scale = match action {
            Zoom::Fit => None,
            Zoom::Actual => Some(1.),
            Zoom::By(f) => Some((old * f).clamp(frame.fit.min(0.05), frame.fit.max(32.))),
        };
        let new = scale.unwrap_or(frame.fit);
        let anchor = at.unwrap_or(frame.centre) - frame.centre;
        // Keep the source pixel under the pointer stationary until an edge meets the viewport.
        let pan = frame.constrain(anchor + (frame.constrain(self.pan, old) - anchor) * (new / old), new);
        if (self.scale, self.pan) != (scale, pan) {
            self.scale = scale;
            self.pan = pan;
            cx.notify();
        }
    }

    pub fn key(&mut self, key: &Keystroke, window: &Window, cx: &mut Context<Self>) -> bool {
        let action = match crate::keys::key_of(key).as_ref().and_then(crate::keys::typed) {
            Some('+' | '=') => Zoom::By(STEP),
            Some('-') => Zoom::By(1. / STEP),
            Some('0') => Zoom::Fit,
            Some('1') => Zoom::Actual,
            _ => return false,
        };
        self.zoom(action, None, window, cx);
        true
    }
}

#[cfg(feature = "shots")]
pub fn scene_header(c: &ViewCtx, window: &mut Window, cx: &mut App) -> AnyElement {
    let viewer =
        cx.new(|cx| Viewer::new(ImageRef { mime: "image/png".into(), bytes: 268000, ..Default::default() }, 1, cx));
    let close: Close = Rc::new(|_, _| {});
    header(c, &viewer, &close, Some(Frame::new((1800, 1024), window).fit), cx)
}
fn header(c: &ViewCtx, viewer: &Entity<Viewer>, close: &Close, scale: Option<f32>, cx: &App) -> AnyElement {
    let t = c.t;
    let v = viewer.read(cx);
    let zoom_control = |id: &'static str, label: &'static str, tip: &'static str, key, action| {
        let handle = viewer.clone();
        press::tip(
            press::pressable_fill(
                id,
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .h(pt(metrics::CONTROL_H))
                    .min_w(pt(metrics::CONTROL_H))
                    .px(pt(metrics::GRID))
                    .rounded(pt(metrics::RADIUS))
                    .debug_selector(move || id.into())
                    .child(label),
                Some(t.fill),
                press::KeyRoute::Nav(key),
                move |_, w, cx| handle.update(cx, |v, cx| v.zoom(action, None, w, cx)),
            ),
            tip,
        )
    };
    let x = close.clone();
    let bar = ui(t)
        .flex()
        .flex_none()
        .items_center()
        .h(pt(BAR))
        .bg(t.raised)
        .px(pt(metrics::GRID))
        .when(cfg!(target_os = "macos"), |d| d.pl(pt(metrics::TRAFFIC_LIGHTS_W)))
        .gap(pt(metrics::GRID))
        .child(press::tip(
            press::pressable_fill(
                "quicklook-close",
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(pt(metrics::CONTROL_H))
                    .rounded(pt(metrics::RADIUS))
                    .debug_selector(|| "quicklook-close".into())
                    .child(icon(Icon::X, ty::BODY, t.secondary)),
                Some(t.fill),
                press::KeyRoute::Nav("Esc"),
                move |_, w, cx| x(w, cx),
            ),
            c.tip_prim("Close", Prim::Cancel),
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .gap(pt(metrics::PAD))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().font_weight(ty::BODY.emphasized).child(v.title.clone()))
                .child(div().text_color(t.secondary).child(v.label.clone())),
        )
        .when_some(scale, |bar, s| {
            bar.child(zoom_control("quicklook-out", "−", "Zoom out (−)", "-", Zoom::By(1. / STEP)))
                .child(div().w(pt(metrics::SWITCH_W)).text_center().child(format!("{:.0}%", s * 100.)))
                .child(zoom_control("quicklook-in", "+", "Zoom in (+)", "+", Zoom::By(STEP)))
                .child(zoom_control("quicklook-fit", "Fit", "Fit to window (0)", "0", Zoom::Fit))
                .child(zoom_control("quicklook-actual", "1:1", "Actual pixels (1)", "1", Zoom::Actual))
        });
    bar.into_any_element()
}
pub fn view(c: &ViewCtx, viewer: &Entity<Viewer>, close: &Close, window: &mut Window, cx: &App) -> AnyElement {
    let t = c.t;
    let v = viewer.read(cx);
    let frame = v.dimensions.map(|s| Frame::new(s, window));
    let scale = v.scale.or_else(|| frame.as_ref().map(|f| f.fit));
    let bar = header(c, viewer, close, scale, cx);
    let canvas = div().flex_1().relative().min_h_0().overflow_hidden().bg(t.well);
    let canvas = if let (Some(file), Some(frame), Some(s)) = (&v.file, frame, scale) {
        let size = frame.actual * s;
        let pan = frame.constrain(v.pan, s);
        let origin = frame.half + pan - size * 0.5;
        let wheel = viewer.clone();
        let down = viewer.clone();
        let drag = viewer.clone();
        let up = viewer.clone();
        let canvas = canvas
            .child(
                div()
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(size.x)
                    .h(size.y)
                    .debug_selector(|| "quicklook-image".into())
                    .child(gpui::img(file.clone()).size_full()),
            )
            .on_scroll(move |ev, w, cx| {
                cx.stop_propagation();
                let dy = f32::from(ev.delta.pixel_delta(px_in(w, metrics::ROW_H)).y);
                if dy != 0. {
                    wheel.update(cx, |v, cx| v.zoom(Zoom::By((dy / 150.).exp()), Some(ev.position), w, cx));
                }
            });
        let canvas = press::surface_down(canvas, move |ev, w, cx| {
            down.update(cx, |v, cx| {
                if ev.click_count == 2 {
                    v.zoom(if v.scale.is_some() { Zoom::Fit } else { Zoom::Actual }, Some(ev.position), w, cx)
                } else {
                    v.drag = Some(ev.position)
                }
            });
        });
        press::surface_up(canvas, move |_, _, cx| up.update(cx, |v, _| v.drag = None)).on_mouse_move(
            move |ev, _, cx| {
                if ev.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                drag.update(cx, |v, cx| {
                    if let Some(last) = v.drag {
                        v.drag = Some(ev.position);
                        let next = frame.constrain(frame.constrain(v.pan, s) + (ev.position - last), s);
                        if next != v.pan {
                            v.pan = next;
                            cx.notify();
                        }
                    }
                });
            },
        )
    } else {
        canvas
            .flex()
            .items_center()
            .justify_center()
            .child(small(t).child(v.error.clone().unwrap_or_else(|| "Loading the picture…".into())))
    };
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .flex_col()
        .debug_selector(|| "quicklook".into())
        .child(bar)
        .child(canvas)
        .into_any_element()
}
