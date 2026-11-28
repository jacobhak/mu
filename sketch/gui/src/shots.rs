//! `--shots <dir>`: renders the scenes headless (GPUI's offscreen Metal renderer: no window on screen, no focus
//! taken) into contact sheets. A scene whose point is a floating panel or a palette is cropped to it, and the crops
//! are packed together; every other scene is its tabs side by side, with runs of identical rows (the empty top of a
//! bottom-anchored transcript) cut short. Each sheet holds the dark palette above the light one, and stays under
//! `MAX_PIXELS`, so an image viewer that scales large images down shows it at full size.
use crate::data::{self, Data};
use crate::shell::{self, Place, SceneOverlay, Shell};
use crate::theme::{Theme, metrics};
use crate::views::ViewCtx;
use crate::views::settings::{self, Pane, Settings};
use anyhow::{Context as _, Result};
use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, Entity, HeadlessAppContext, Window, div, px, size};
use image::{GenericImage as _, Rgba, RgbaImage, imageops};
use std::path::Path;
use std::sync::Arc;

/// The window size of the interactive sketch.
const WIN: (f32, f32) = (1500.0, 900.0);
/// Dark, then light (catppuccin, catppuccin-latte).
const PALETTES: [usize; 2] = [0, 2];
/// A sheet of packed panels is at most this wide and tall, in pixels.
const SHEET_W: u32 = 1500;
const SHEET_H: u32 = 2300;
const GAP: u32 = 24;
/// The most pixels a sheet holds.
const MAX_PIXELS: u64 = 3_500_000;
/// A run of identical rows longer than this is cut to it.
const KEEP_ROWS: u32 = 32;

pub fn run(out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    let text = gpui_platform::current_platform(true).text_system();
    let mut cx =
        HeadlessAppContext::with_platform(text, Arc::new(crate::Assets), gpui_platform::current_headless_renderer);
    cx.allow_parking();

    let scenes = shell::scene_specs();
    let mut panels: Vec<(String, Vec<RgbaImage>)> = vec![];
    let mut sheets = 0;
    for (ix, (name, tabs, overlay)) in scenes.iter().enumerate().skip(1) {
        let panel = overlay.filter(|o| is_panel(name, o));
        let mut per_palette = vec![];
        for p in PALETTES {
            per_palette.push(match panel {
                Some(o) => vec![crop(render(&mut cx, WIN.0, WIN.1, |_, cx| cx.new(|_| Panel::new(o, p)))?)],
                None => {
                    let mut tiles = vec![];
                    for tab in 0..*tabs {
                        let ix = ix.to_string();
                        tiles.push(collapse(&render(&mut cx, WIN.0, WIN.1, |_, cx| {
                            cx.new(|cx| Shell::open(cx, Some(&ix), Some(tab), p))
                        })?));
                    }
                    tiles
                }
            });
        }
        match panel {
            Some(_) => panels.push((name.clone(), per_palette.into_iter().flatten().collect())),
            None => {
                let pages = paginate(&per_palette, 2);
                let many = pages.len() > 1;
                for (n, page) in pages.into_iter().enumerate() {
                    sheets += 1;
                    let part = if many { format!("-{}", n + 1) } else { String::new() };
                    save(&page, &out.join(format!("{sheets:02}-{}{part}.png", slug(name))))?;
                }
            }
        }
    }
    for (i, group) in pack(&panels).into_iter().enumerate() {
        let first = slug(&panels[group[0]].0);
        let mut both = vec![];
        for p in 0..PALETTES.len() {
            let imgs: Vec<&RgbaImage> = group.iter().map(|g| &panels[*g].1[p]).collect();
            both.push(flow(&imgs));
        }
        save(&stack(&both), &out.join(format!("{:02}-panels-{first}.png", sheets + i + 1)))?;
    }
    let mut per_palette = vec![];
    for p in PALETTES {
        let mut panes = vec![];
        for pane in Pane::ALL {
            panes.push(render(&mut cx, settings::WIDTH, settings::HEIGHT, |_, cx| {
                cx.new(|cx| Settings::with_palette(pane, None, p, cx))
            })?);
        }
        per_palette.push(panes);
    }
    for (n, page) in paginate(&per_palette, 3).into_iter().enumerate() {
        save(&page, &out.join(format!("99-settings-{}.png", n + 1)))?;
    }
    Ok(())
}

/// Sheets of the same few tabs in every palette (palettes stacked, up to `cols` tabs side by side), each under
/// `MAX_PIXELS`: as many tabs per sheet as fit.
fn paginate(per_palette: &[Vec<RgbaImage>], cols: usize) -> Vec<RgbaImage> {
    let n = per_palette.first().map_or(0, Vec::len);
    let mut out = vec![];
    let mut at = 0;
    while at < n {
        let mut take = cols.min(n - at);
        loop {
            let sheet = stack(&per_palette.iter().map(|tabs| grid(&tabs[at..at + take], cols)).collect::<Vec<_>>());
            if take == 1 || u64::from(sheet.width()) * u64::from(sheet.height()) <= MAX_PIXELS {
                out.push(sheet);
                break;
            }
            take -= 1;
        }
        at += take;
    }
    out
}

/// The image with every run of identical rows cut to `KEEP_ROWS`.
fn collapse(img: &RgbaImage) -> RgbaImage {
    let w = img.width() as usize * 4;
    let raw = img.as_raw();
    let mut rows: Vec<&[u8]> = vec![];
    let mut run = 0;
    for y in 0..img.height() as usize {
        let row = &raw[y * w..(y + 1) * w];
        run = if rows.last() == Some(&row) { run + 1 } else { 0 };
        if run < KEEP_ROWS as usize {
            rows.push(row);
        }
    }
    let data: Vec<u8> = rows.concat();
    RgbaImage::from_raw(img.width(), rows.len() as u32, data).expect("whole rows")
}

/// A scene whose point is one panel or palette over the window: setup flows and pickers.
fn is_panel(name: &str, o: &SceneOverlay) -> bool {
    matches!(o.place, Place::Centre | Place::Top) && !name.contains("picture")
}

fn render<V: Render + 'static>(
    cx: &mut HeadlessAppContext,
    w: f32,
    h: f32,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> Result<RgbaImage> {
    let win: AnyWindowHandle = cx.open_window(size(px(w), px(h)), build)?.into();
    cx.simulate_window_scale_factor_change(win, 1.0);
    // Icons and pictures load asynchronously: draw until they are in.
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_window(win, |_, window, cx| window.draw(cx).clear(cx))?;
    }
    let img = cx.capture_screenshot(win).context("render a scene")?;
    cx.update_window(win, |_, window, _| window.remove_window())?;
    cx.run_until_parked();
    Ok(img)
}

/// A scene's overlay alone, on the chrome, for cropping.
struct Panel {
    data: Data,
    theme: Theme,
    o: SceneOverlay,
}

impl Panel {
    fn new(o: SceneOverlay, palette: usize) -> Self {
        Self { data: data::build(), theme: Theme::build(palette), o }
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let c = ViewCtx {
            t,
            data: &self.data,
            session: self.o.session,
            focused: true,
            wide: false,
            pinned: false,
            dimmed: false,
        };
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(metrics::PAD_WIDE))
            .bg(t.chrome)
            .text_color(t.text)
            .child((self.o.render)(&c))
    }
}

/// The image cut to what differs from its top-left pixel, plus a margin for the shadow.
fn crop(img: RgbaImage) -> RgbaImage {
    let bg = *img.get_pixel(0, 0);
    let differs = |p: &Rgba<u8>| p.0.iter().zip(bg.0).any(|(a, b)| a.abs_diff(b) > 6);
    let (mut x0, mut y0, mut x1, mut y1) = (img.width(), img.height(), 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if differs(p) {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x1 < x0 {
        return img;
    }
    let m = 8;
    let (x0, y0) = (x0.saturating_sub(m), y0.saturating_sub(m));
    let (x1, y1) = ((x1 + m).min(img.width() - 1), (y1 + m).min(img.height() - 1));
    imageops::crop_imm(&img, x0, y0, x1 - x0 + 1, y1 - y0 + 1).to_image()
}

/// Images in rows of `cols`, separated by a gap.
fn grid(imgs: &[RgbaImage], cols: usize) -> RgbaImage {
    let refs: Vec<&RgbaImage> = imgs.iter().collect();
    let rows: Vec<&[&RgbaImage]> = refs.chunks(cols).collect();
    let w = rows.iter().map(|r| r.iter().map(|i| i.width()).sum::<u32>() + GAP * (r.len() as u32 - 1)).max();
    let h: u32 = rows.iter().map(|r| r.iter().map(|i| i.height()).max().unwrap_or(0)).sum::<u32>()
        + GAP * (rows.len() as u32).saturating_sub(1);
    let mut out = RgbaImage::from_pixel(w.unwrap_or(1), h.max(1), Rgba([128, 128, 128, 255]));
    let mut y = 0;
    for r in rows {
        let mut x = 0;
        for i in r {
            out.copy_from(*i, x, y).expect("fits");
            x += i.width() + GAP;
        }
        y += r.iter().map(|i| i.height()).max().unwrap_or(0) + GAP;
    }
    out
}

/// Images left to right, wrapping at `SHEET_W`.
fn flow(imgs: &[&RgbaImage]) -> RgbaImage {
    let mut rows: Vec<Vec<RgbaImage>> = vec![vec![]];
    let mut x = 0;
    for i in imgs {
        if x > 0 && x + i.width() > SHEET_W {
            rows.push(vec![]);
            x = 0;
        }
        x += i.width() + GAP;
        rows.last_mut().expect("a row").push((*i).clone());
    }
    let rows: Vec<RgbaImage> = rows.iter().map(|r| grid(r, r.len())).collect();
    stack(&rows)
}

/// Images top to bottom.
fn stack(imgs: &[RgbaImage]) -> RgbaImage {
    grid(imgs, 1)
}

/// Groups of panels whose flowed sheet (both palettes) stays within `SHEET_H`.
fn pack(panels: &[(String, Vec<RgbaImage>)]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = vec![];
    let mut cur: Vec<usize> = vec![];
    for i in 0..panels.len() {
        cur.push(i);
        let height: u32 =
            (0..PALETTES.len()).map(|p| flow(&cur.iter().map(|g| &panels[*g].1[p]).collect::<Vec<_>>()).height()).sum();
        if height > SHEET_H && cur.len() > 1 {
            cur.pop();
            groups.push(std::mem::take(&mut cur));
            cur.push(i);
        }
    }
    if !cur.is_empty() {
        groups.push(cur);
    }
    groups
}

fn slug(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn save(img: &RgbaImage, path: &Path) -> Result<()> {
    img.save(path).with_context(|| format!("write {}", path.display()))?;
    println!("{}", path.display());
    Ok(())
}
