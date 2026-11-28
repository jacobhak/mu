//! `--shots <dir>`: renders the scenes headless (GPUI's offscreen Metal renderer: no window on screen, no focus
//! taken) into one set of contact sheets per area (transcript, requests, workspace, setup, app, settings). Each tab
//! is cropped to what it is about: a floating panel or palette to the panel, a tab of one tile to that tile, and
//! anything else (splits, bars, menus, banners) is the whole window. Every item is captioned and drawn in the dark
//! palette; each area adds a light sheet of its scenes' first tabs, to check contrast. Runs of identical rows (the
//! empty top of a bottom-anchored transcript) are cut short.
use crate::data::{self, Data};
use crate::shell::{self, LONE_TILE, Place, SceneOverlay, Shell, TabSpec};
use crate::theme::{Theme, metrics, ty};
use crate::views::ViewCtx;
use crate::views::settings::{self, Pane, Settings};
use anyhow::{Context as _, Result};
use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, Entity, HeadlessAppContext, SharedString, Window, div, px, size};
use image::{GenericImage as _, Rgba, RgbaImage, imageops};
use std::path::Path;
use std::sync::Arc;

/// The window the scenes render in: a laptop-sized window, so a lone tile and its pair fit one sheet's width.
const WIN: (f32, f32) = (1200.0, 800.0);
/// catppuccin, and catppuccin-latte for the light check.
const DARK: usize = 0;
const LIGHT: usize = 2;
/// A sheet wraps its items at this width and holds at most `MAX_PIXELS`.
const SHEET_W: u32 = 1700;
const MAX_PIXELS: u64 = 6_000_000;
const GAP: u32 = 24;
/// A run of identical rows longer than this is cut to it.
const KEEP_ROWS: u32 = 32;
const SHEET_BG: Rgba<u8> = Rgba([128, 128, 128, 255]);

pub fn run(out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    let text = gpui_platform::current_platform(true).text_system();
    let mut cx =
        HeadlessAppContext::with_platform(text, Arc::new(crate::Assets), gpui_platform::current_headless_renderer);
    cx.allow_parking();

    let mut areas: Vec<Area> = vec![];
    for (ix, (name, tabs)) in shell::scene_specs().iter().enumerate().skip(1) {
        let area = name.split_once(':').map_or("Workspace", |(a, _)| a);
        if areas.last().is_none_or(|a| a.name != area) {
            areas.push(Area { name: area.to_string(), dark: vec![], light: vec![] });
        }
        for (tab, spec) in tabs.iter().enumerate() {
            let caption = format!("{name} · {}", spec.title);
            let item = stack(&[label(&mut cx, &caption)?, shot(&mut cx, ix, tab, spec, DARK)?]);
            let a = areas.last_mut().expect("an area");
            a.dark.push(item);
            // The light check: each scene's first tab.
            if tab == 0 {
                let item = stack(&[label(&mut cx, &caption)?, shot(&mut cx, ix, tab, spec, LIGHT)?]);
                areas.last_mut().expect("an area").light.push(item);
            }
        }
    }

    let mut settings = Area { name: "Settings".into(), dark: vec![], light: vec![] };
    for pane in Pane::ALL {
        let caption = format!("Settings · {}", pane.title());
        let pane_shot = |cx: &mut HeadlessAppContext, p| {
            render(cx, settings::WIDTH, settings::HEIGHT, |_, cx| {
                cx.new(|cx| Settings::with_palette(pane, None, p, cx))
            })
            .map(|i| collapse(&i))
        };
        settings.dark.push(stack(&[label(&mut cx, &caption)?, pane_shot(&mut cx, DARK)?]));
        if matches!(pane, Pane::Accounts | Pane::Keys) {
            settings.light.push(stack(&[label(&mut cx, &caption)?, pane_shot(&mut cx, LIGHT)?]));
        }
    }
    areas.push(settings);

    let mut n = 0;
    for a in &areas {
        for (kind, items) in [("", &a.dark), ("-light", &a.light)] {
            let sheets = pack(items);
            for (k, sheet) in sheets.iter().enumerate() {
                n += 1;
                let part = if sheets.len() > 1 { format!("-{}", k + 1) } else { String::new() };
                save(sheet, &out.join(format!("{n:02}-{}{kind}{part}.png", a.name.to_lowercase())))?;
            }
        }
    }
    Ok(())
}

/// An area's sheets: every tab in the dark palette, and a light check of each scene's first tab.
struct Area {
    name: String,
    dark: Vec<RgbaImage>,
    light: Vec<RgbaImage>,
}

/// One tab in one palette, cropped to what it is about: a floating panel or palette to the panel, a lone tile to
/// the tile, anything else (splits, bars, menus, banners, the theme's live preview) the whole window.
fn shot(cx: &mut HeadlessAppContext, scene: usize, tab: usize, spec: &TabSpec, p: usize) -> Result<RgbaImage> {
    let panel = spec.overlay.filter(|o| matches!(o.place, Place::Centre | Place::Top) && spec.title != "Picture");
    let ix = scene.to_string();
    let shell = |_: &mut Window, cx: &mut App| cx.new(|cx| Shell::open(cx, Some(&ix), Some(tab), p));
    Ok(match panel {
        Some(o) => crop(render(cx, WIN.0, WIN.1, |_, cx| cx.new(|_| Panel::new(o, p)))?),
        None if spec.lone && spec.overlay.is_none() => {
            LONE_TILE.with(|c| c.set(None));
            let img = render(cx, WIN.0, WIN.1, shell)?;
            match LONE_TILE.with(|c| c.get()) {
                Some(b) => collapse(
                    &imageops::crop_imm(
                        &img,
                        f32::from(b.origin.x) as u32,
                        f32::from(b.origin.y) as u32,
                        f32::from(b.size.width) as u32,
                        f32::from(b.size.height) as u32,
                    )
                    .to_image(),
                ),
                None => collapse(&img),
            }
        }
        None => collapse(&render(cx, WIN.0, WIN.1, shell)?),
    })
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

/// An item's caption: the scene and the tab, in the sheet's grey.
fn label(cx: &mut HeadlessAppContext, text: &str) -> Result<RgbaImage> {
    let text: SharedString = text.to_string().into();
    let img = render(cx, SHEET_W as f32, ty::HEADLINE.line + 2.0 * metrics::GRID, |_, cx| cx.new(|_| Label(text)))?;
    Ok(crop(img))
}

struct Label(SharedString);

impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let [r, g, b, _] = SHEET_BG.0;
        div()
            .size_full()
            .px(px(metrics::GRID))
            .bg(gpui::rgb(u32::from_be_bytes([0, r, g, b])))
            .text_color(gpui::white())
            .text_size(px(ty::HEADLINE.size))
            .font_weight(ty::HEADLINE.emphasized)
            .child(self.0.clone())
    }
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

/// The image cut to what differs from its top-left pixel, plus a margin. The threshold leaves out the far, faint
/// part of an overlay's shadow, which otherwise frames the panel in a wide band of chrome.
fn crop(img: RgbaImage) -> RgbaImage {
    let bg = *img.get_pixel(0, 0);
    let differs = |p: &Rgba<u8>| p.0.iter().zip(bg.0).any(|(a, b)| a.abs_diff(b) > 24);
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

/// Images in rows of `cols`, separated by a gap, left-aligned.
fn grid(imgs: &[&RgbaImage], cols: usize) -> RgbaImage {
    let rows: Vec<&[&RgbaImage]> = imgs.chunks(cols).collect();
    let w = rows.iter().map(|r| r.iter().map(|i| i.width()).sum::<u32>() + GAP * (r.len() as u32 - 1)).max();
    let h: u32 = rows.iter().map(|r| r.iter().map(|i| i.height()).max().unwrap_or(0)).sum::<u32>()
        + GAP * (rows.len() as u32).saturating_sub(1);
    let mut out = RgbaImage::from_pixel(w.unwrap_or(1), h.max(1), SHEET_BG);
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

fn stack(imgs: &[RgbaImage]) -> RgbaImage {
    grid(&imgs.iter().collect::<Vec<_>>(), 1)
}

/// Items left to right, wrapping at `SHEET_W`, top to bottom.
fn flow(imgs: &[&RgbaImage]) -> RgbaImage {
    let mut rows: Vec<Vec<&RgbaImage>> = vec![vec![]];
    let mut x = 0;
    for i in imgs {
        if x > 0 && x + i.width() > SHEET_W {
            rows.push(vec![]);
            x = 0;
        }
        x += i.width() + GAP;
        rows.last_mut().expect("a row").push(*i);
    }
    let rows: Vec<RgbaImage> = rows.iter().map(|r| grid(r, r.len())).collect();
    stack(&rows)
}

/// An area's items flowed into as few sheets as stay under `MAX_PIXELS`, in order.
fn pack(items: &[RgbaImage]) -> Vec<RgbaImage> {
    let area = |img: &RgbaImage| u64::from(img.width()) * u64::from(img.height());
    let mut groups: Vec<Vec<&RgbaImage>> = vec![];
    let mut cur: Vec<&RgbaImage> = vec![];
    for i in items {
        cur.push(i);
        if cur.len() > 1 && area(&flow(&cur)) > MAX_PIXELS {
            cur.pop();
            groups.push(std::mem::replace(&mut cur, vec![i]));
        }
    }
    groups.push(cur);
    // A short last sheet joins the one before it rather than standing alone.
    if groups.len() > 1 && area(&flow(groups.last().expect("a group"))) < MAX_PIXELS / 4 {
        let tail = groups.pop().expect("a group");
        groups.last_mut().expect("a group").extend(tail);
    }
    groups.iter().map(|g| flow(g)).collect()
}

fn save(img: &RgbaImage, path: &Path) -> Result<()> {
    img.save(path).with_context(|| format!("write {}", path.display()))?;
    println!("{}", path.display());
    Ok(())
}
