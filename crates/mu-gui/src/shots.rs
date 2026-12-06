//! `mu-gui --shots <dir>`: the scenes (`scenes::all`) rendered headless (GPUI's offscreen renderer: no window on
//! screen, no focus taken) into contact sheets, one set per area. Every scene is drawn in the dark palette; scenes
//! that say so are drawn in the light one too, on a `-light` sheet. A run of identical rows (the empty top of a
//! bottom-anchored transcript) is cut short. What each scene painted is checked too (`check.rs`: contrast, clipping,
//! overflow): the sheets are written, then the run fails listing every finding.
mod check;

use crate::scenes::{self, Scene};
use crate::theme::{Theme, metrics, ty};
use anyhow::{Context as _, Result};
use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, Entity, HeadlessAppContext, SharedString, Window, div, px, size};
use image::{GenericImage as _, Rgba, RgbaImage};
use std::path::Path;
use std::sync::Arc;

/// noir, and catppuccin-latte for the light check (`theme::PALETTES`).
const DARK: usize = 0;
const LIGHT: usize = 3;
/// A sheet wraps its items at this width and holds at most `MAX_PIXELS`.
const SHEET_W: u32 = 1700;
const MAX_PIXELS: u64 = 6_000_000;
const GAP: u32 = 24;
/// A run of identical rows longer than this is cut to it.
const KEEP_ROWS: u32 = 32;
const SHEET_BG: Rgba<u8> = Rgba([128, 128, 128, 255]);

/// Scenes that draw one colour on purpose: the empty agent list shows nothing, not even its find field (the owner's
/// empty-state rule).
const BLANK_BY_DESIGN: &[&str] = &["agents, empty"];

/// The scene being drawn, for the watchdog's message.
static CURRENT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// A scene that never settles (a blink or animation timer that keeps `run_until_parked` going) would spin a core
/// for ever: each scene gets `MU_SHOTS_TIMEOUT` seconds (default 60), then the process says which one and exits.
fn watchdog() {
    let limit = std::env::var("MU_SHOTS_TIMEOUT").ok().and_then(|v| v.parse().ok()).unwrap_or(60u64);
    std::thread::spawn(move || {
        let mut last = (String::new(), std::time::Instant::now());
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now = CURRENT.lock().map(|c| c.clone()).unwrap_or_default();
            if now != last.0 {
                last = (now, std::time::Instant::now());
            } else if last.1.elapsed().as_secs() >= limit && !last.0.is_empty() {
                eprintln!("shots: `{}` did not finish in {limit}s (it never settles); exiting", last.0);
                std::process::exit(3);
            }
        }
    });
}

/// Renders the scenes whose `area` or `name` contains `only` (all of them when it is empty).
pub fn run(out: &Path, only: &str) -> Result<()> {
    std::fs::create_dir_all(out)?;
    watchdog();
    let text = gpui_platform::current_platform(true).text_system();
    crate::theme::resolve_fonts(&text.all_font_names());
    let capture = check::Capture::default();
    let mut chars = check::chars(text.clone());
    let mut found = check::Findings::default();
    let mut cx = HeadlessAppContext::with_platform(
        text,
        Arc::new(crate::assets::Assets),
        capture.factory(gpui_platform::current_headless_renderer),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(crate::views::StillGlyphs));

    let mut areas: Vec<Area> = vec![];
    for scene in scenes::all().iter().filter(|s| only.is_empty() || s.area.contains(only) || s.name.contains(only)) {
        if areas.last().is_none_or(|a| a.name != scene.area) {
            areas.push(Area { name: scene.area.to_string(), dark: vec![], light: vec![] });
        }
        let caption = format!("{} · {}", scene.area, scene.name);
        if let Ok(mut c) = CURRENT.lock() {
            c.clone_from(&caption);
        }
        let area = areas.last_mut().expect("an area");
        for (palette, sheet) in [(DARK, true), (LIGHT, false)] {
            if !sheet && !scene.light {
                continue;
            }
            let head = label(&mut cx, &caption)?;
            let img = shot(&mut cx, scene, palette)?;
            let theme = Theme::build(palette);
            let f = check::check(scene.name, &theme, scene.width, scene.height, &capture.take(), &mut chars);
            found.failing.extend(f.failing);
            found.advisory.extend(f.advisory);
            let item = stack(&[head, img]);
            if sheet { area.dark.push(item) } else { area.light.push(item) }
        }
    }

    // Packing and writing the sheets is not a scene: the watchdog's clock is for scenes.
    if let Ok(mut c) = CURRENT.lock() {
        c.clear();
    }
    let mut n = 0;
    for a in &areas {
        for (kind, items) in [("", &a.dark), ("-light", &a.light)] {
            if items.is_empty() {
                continue;
            }
            let sheets = pack(items);
            for (k, sheet) in sheets.iter().enumerate() {
                n += 1;
                let part = if sheets.len() > 1 { format!("-{}", k + 1) } else { String::new() };
                save(sheet, &out.join(format!("{n:02}-{}{kind}{part}.png", a.name.to_lowercase().replace(' ', "-"))))?;
            }
        }
    }
    if !found.advisory.is_empty() {
        eprintln!("shots: {} advisory finding(s), not failing:\n{}", found.advisory.len(), found.advisory.join("\n"));
    }
    anyhow::ensure!(
        found.failing.is_empty(),
        "{} finding(s) in what the scenes painted:\n{}",
        found.failing.len(),
        found.failing.join("\n")
    );
    Ok(())
}

struct Area {
    name: String,
    dark: Vec<RgbaImage>,
    light: Vec<RgbaImage>,
}

fn shot(cx: &mut HeadlessAppContext, scene: &Scene, palette: usize) -> Result<RgbaImage> {
    let build = scene.build;
    let img = render(cx, scene.width, scene.height, move |_, cx| cx.new(|_| Shot { t: Theme::build(palette), build }))?;
    // A scene that draws nothing (an empty window, a panic swallowed into a blank frame) is a failure, except the
    // ones whose point is that nothing shows.
    let first = img.pixels().next().copied();
    anyhow::ensure!(
        BLANK_BY_DESIGN.contains(&scene.name) || img.pixels().any(|p| Some(*p) != first),
        "the scene `{} · {}` renders a single colour",
        scene.area,
        scene.name
    );
    Ok(collapse(&img))
}

/// A scene on the window's background, as a tile shows it.
struct Shot {
    t: Theme,
    build: scenes::Build,
}

impl Render for Shot {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let el = (self.build)(&self.t, window, cx);
        div().size_full().bg(self.t.window).text_color(self.t.text).child(el)
    }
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

/// An item's caption, in the sheet's grey.
fn label(cx: &mut HeadlessAppContext, text: &str) -> Result<RgbaImage> {
    let text: SharedString = text.to_string().into();
    render(cx, SHEET_W as f32, ty::HEADLINE.line + 2.0 * metrics::GRID, |_, cx| cx.new(|_| Label(text)))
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
