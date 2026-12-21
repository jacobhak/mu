//! `mu-gui --shots <dir>`: the scenes (`scenes::all`) rendered headless (GPUI's offscreen renderer: no window on
//! screen, no focus taken) into contact sheets, one set per area. Every scene is drawn in the dark palette; scenes
//! that say so are drawn in the light one too, on a `-light` sheet. A run of identical rows (the empty top of a
//! bottom-anchored transcript) is cut short. What each scene painted is checked too (`check.rs`: contrast, clipping,
//! overflow): the sheets are written, then the run fails listing every finding.
mod check;

use crate::scenes::{self, Scene};
use crate::theme::{Theme, metrics, ty};
use crate::zoom::pt;
use anyhow::{Context as _, Result};
use gpui::prelude::*;
use gpui::{AnyWindowHandle, App, Entity, HeadlessAppContext, SharedString, Window, div, px, size};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, GenericImage as _, ImageEncoder as _, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::BufWriter;
use std::path::Path;
use std::sync::{Arc, Mutex};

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

#[derive(Default, Serialize, Deserialize)]
struct WorkerReport {
    files: Vec<String>,
    advisory: Vec<String>,
    failing: Vec<String>,
}

fn worker_jobs(areas: usize) -> usize {
    let env_jobs = std::env::var("MU_SHOTS_JOBS")
        .or_else(|_| std::env::var("CARGO_BUILD_JOBS"))
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    let default_jobs = std::thread::available_parallelism().map(usize::from).unwrap_or(1).min(4);
    env_jobs.unwrap_or(default_jobs).clamp(1, areas.max(1))
}

/// Renders the scenes whose `area` or `name` contains `only` (all of them when it is empty).
pub fn run(out: &Path, only: &str) -> Result<()> {
    std::fs::create_dir_all(out)?;
    let exact_area = std::env::var_os("MU_SHOTS_EXACT_AREA").is_some();
    let area_filter = std::env::var("MU_SHOTS_AREA_FILTER").ok();
    let matching: Vec<Scene> = scenes::all()
        .into_iter()
        .filter(|s| {
            if let Some(ref area) = area_filter
                && s.area != area
            {
                return false;
            }
            if exact_area { s.area == only } else { only.is_empty() || s.area.contains(only) || s.name.contains(only) }
        })
        .collect();

    // Fan out across areas in worker subprocesses so each gets its own HeadlessAppContext/Vulkan instance.
    if std::env::var_os("MU_SHOTS_WORKER").is_none() {
        let mut area_names: Vec<&'static str> = vec![];
        let mut area_weights: Vec<usize> = vec![];
        for s in &matching {
            let cost = 1 + usize::from(s.light);
            if area_names.last() == Some(&s.area) {
                *area_weights.last_mut().expect("weight") += cost;
            } else {
                area_names.push(s.area);
                area_weights.push(cost);
            }
        }
        let jobs = worker_jobs(area_names.len());
        if area_names.len() > 1 && jobs > 1 {
            return run_parallel(out, only, &area_names, &area_weights, jobs);
        }
    }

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

    let mut label_win = LabelWindow::new(&mut cx)?;
    let mut areas: Vec<Area> = vec![];
    for scene in &matching {
        if areas.last().is_none_or(|a| a.name != scene.area) {
            areas.push(Area { name: scene.area.to_string(), dark: vec![], light: vec![] });
        }
        let caption = format!("{} · {}", scene.area, scene.name);
        if let Ok(mut c) = CURRENT.lock() {
            c.clone_from(&caption);
        }
        let head = label_win.render(&mut cx, &caption)?;
        let _ = capture.take();
        let area = areas.last_mut().expect("an area");
        for (palette, sheet) in [(DARK, true), (LIGHT, false)] {
            if !sheet && !scene.light {
                continue;
            }
            let img = shot(&mut cx, scene, palette)?;
            let theme = Theme::build(palette);
            let f = check::check(scene.name, &theme, scene.width, scene.height, &capture.take(), &mut chars);
            found.failing.extend(f.failing);
            found.advisory.extend(f.advisory);
            let item = stack(&[head.clone(), img]);
            if sheet { area.dark.push(item) } else { area.light.push(item) }
        }
    }
    label_win.close(&mut cx)?;

    // Packing and writing the sheets is not a scene: the watchdog's clock is for scenes.
    if let Ok(mut c) = CURRENT.lock() {
        c.clear();
    }
    let report_path = std::env::var_os("MU_SHOTS_REPORT").map(std::path::PathBuf::from);
    let mut files = vec![];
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
                let suffix = format!("{}{kind}{part}.png", a.name.to_lowercase().replace(' ', "-"));
                let name = format!("{n:02}-{suffix}");
                save(sheet, &out.join(&name), report_path.is_none())?;
                files.push(suffix);
            }
        }
    }
    if let Some(path) = report_path {
        let report = WorkerReport { files, advisory: found.advisory, failing: found.failing };
        std::fs::write(&path, serde_json::to_vec(&report)?).with_context(|| format!("write {}", path.display()))?;
        return Ok(());
    }
    finish_findings(found.advisory, found.failing)
}

fn run_parallel(
    out: &Path,
    only: &str,
    area_names: &[&'static str],
    area_weights: &[usize],
    jobs: usize,
) -> Result<()> {
    let exe = std::env::current_exe().context("resolve current executable")?;
    // Schedule largest areas first (LPT) so heavy areas don't straggle at the end; results stay in original order.
    let mut order: Vec<usize> = (0..area_names.len()).collect();
    order.sort_by(|&a, &b| area_weights[b].cmp(&area_weights[a]).then_with(|| a.cmp(&b)));
    let queue = Mutex::new(order.into_iter());
    let results: Mutex<Vec<Option<Result<WorkerReport>>>> = Mutex::new((0..area_names.len()).map(|_| None).collect());

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let idx = {
                        let mut q = queue.lock().expect("queue lock");
                        q.next()
                    };
                    let Some(idx) = idx else { break };
                    let area = area_names[idx];
                    let worker_dir = out.join(format!(".worker-{idx:02}"));
                    let res = run_worker(&exe, &worker_dir, area, only);
                    results.lock().expect("results lock")[idx] = Some(res);
                }
            });
        }
    });

    let mut advisory = vec![];
    let mut failing = vec![];
    let mut n = 0usize;
    let mut first_err: Option<anyhow::Error> = None;

    for (idx, slot) in results.into_inner().expect("results lock").into_iter().enumerate() {
        let worker_dir = out.join(format!(".worker-{idx:02}"));
        let report = match slot.expect("worker result") {
            Ok(r) => r,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&worker_dir);
                if first_err.is_none() {
                    first_err = Some(e);
                }
                continue;
            }
        };
        for (k, suffix) in report.files.into_iter().enumerate() {
            n += 1;
            let src = worker_dir.join(format!("{:02}-{suffix}", k + 1));
            let dst = out.join(format!("{n:02}-{suffix}"));
            std::fs::rename(&src, &dst).with_context(|| format!("move {} to {}", src.display(), dst.display()))?;
            println!("{}", dst.display());
        }
        let _ = std::fs::remove_dir_all(&worker_dir);
        advisory.extend(report.advisory);
        failing.extend(report.failing);
    }

    if let Some(err) = first_err {
        return Err(err);
    }
    finish_findings(advisory, failing)
}

#[allow(clippy::disallowed_methods, reason = "starts this renderer again; it reads no profile")]
fn run_worker(exe: &Path, worker_dir: &Path, area: &str, only: &str) -> Result<WorkerReport> {
    let _ = std::fs::remove_dir_all(worker_dir);
    std::fs::create_dir_all(worker_dir)?;
    let report_path = worker_dir.join("report.json");
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--shots").arg(worker_dir);
    // When no filter was passed, match the exact area; otherwise pass the original filter and
    // let the worker narrow further only if needed (exact area is only used when `only` is empty).
    if only.is_empty() {
        cmd.arg(area).env("MU_SHOTS_EXACT_AREA", "1");
    } else {
        cmd.arg(only).env("MU_SHOTS_AREA_FILTER", area);
    }
    let output = cmd
        .env("MU_SHOTS_WORKER", "1")
        .env("MU_SHOTS_REPORT", &report_path)
        .output()
        .with_context(|| format!("spawn shots worker for `{area}`"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("shots worker for `{area}` failed ({}): {}", output.status, stderr.trim());
    }
    let bytes = std::fs::read(&report_path).with_context(|| format!("read {}", report_path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("parse {}", report_path.display()))
}

fn finish_findings(advisory: Vec<String>, failing: Vec<String>) -> Result<()> {
    if !advisory.is_empty() {
        eprintln!("shots: {} advisory finding(s), not failing:\n{}", advisory.len(), advisory.join("\n"));
    }
    anyhow::ensure!(
        failing.is_empty(),
        "{} finding(s) in what the scenes painted:\n{}",
        failing.len(),
        failing.join("\n")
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
    // Icons and pictures load asynchronously: draw until they are in.
    render_frames(cx, w, h, 3, build)
}

fn render_frames<V: Render + 'static>(
    cx: &mut HeadlessAppContext,
    w: f32,
    h: f32,
    frames: usize,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> Result<RgbaImage> {
    let win: AnyWindowHandle = cx.open_window(size(px(w), px(h)), build)?.into();
    cx.simulate_window_scale_factor_change(win, 1.0);
    for _ in 0..frames {
        cx.run_until_parked();
        cx.update_window(win, |_, window, cx| window.draw(cx).clear(cx))?;
    }
    let img = cx.capture_screenshot(win).context("render a scene")?;
    cx.update_window(win, |_, window, _| window.remove_window())?;
    cx.run_until_parked();
    Ok(img)
}

/// One reused offscreen window for caption bars, avoiding a new Vulkan surface per scene.
struct LabelWindow {
    win: AnyWindowHandle,
    entity: Entity<Label>,
}

impl LabelWindow {
    fn new(cx: &mut HeadlessAppContext) -> Result<Self> {
        let mut entity_slot = None;
        let win: AnyWindowHandle = cx
            .open_window(size(px(SHEET_W as f32), px(ty::HEADLINE.line + 2.0 * metrics::GRID)), |_, cx| {
                let e = cx.new(|_| Label(SharedString::default()));
                entity_slot = Some(e.clone());
                e
            })?
            .into();
        cx.simulate_window_scale_factor_change(win, 1.0);
        Ok(Self { win, entity: entity_slot.expect("label entity") })
    }

    fn render(&mut self, cx: &mut HeadlessAppContext, text: &str) -> Result<RgbaImage> {
        let text: SharedString = text.to_string().into();
        self.entity.update(cx, |label, cx| {
            label.0 = text;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(self.win, |_, window, cx| window.draw(cx).clear(cx))?;
        cx.capture_screenshot(self.win).context("render a caption")
    }

    fn close(self, cx: &mut HeadlessAppContext) -> Result<()> {
        cx.update_window(self.win, |_, window, _| window.remove_window())?;
        cx.run_until_parked();
        Ok(())
    }
}

struct Label(SharedString);

impl Render for Label {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let [r, g, b, _] = SHEET_BG.0;
        div()
            .size_full()
            .px(pt(metrics::GRID))
            .bg(gpui::rgb(u32::from_be_bytes([0, r, g, b])))
            .text_color(gpui::white())
            .text_size(pt(ty::HEADLINE.size))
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

fn save(img: &RgbaImage, path: &Path, print: bool) -> Result<()> {
    let file = std::fs::File::create(path).with_context(|| format!("create {}", path.display()))?;
    let encoder = PngEncoder::new_with_quality(BufWriter::new(file), CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(img.as_raw(), img.width(), img.height(), ColorType::Rgba8.into())
        .with_context(|| format!("write {}", path.display()))?;
    if print {
        println!("{}", path.display());
    }
    Ok(())
}
