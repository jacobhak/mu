//! The artifacts of the ask on screen: their bytes brought to this machine's blob store, a document's page read from
//! disk, a page or file handed to the system's app, and the surface the layouts draw (`views::artifact`).
//!
//! Nothing here runs in a frame: `sync_artifacts` is called when something changed (`settle`), starts what is wanted
//! and drops what is not, and a task that finishes after the ask is gone finds nothing to update.

use super::*;
use crate::views::artifact::{self, Card, Handlers, Part, Shown};
use crate::zoom::pt;
use base64::Engine as _;
use mu_base::config::AskLayout;
use mu_base::events::{Artifact, ArtifactKind};
use mu_front::artifact::{Page, as_markdown, read_page};
use mu_front::ask::StripFlow;
use mu_front::host::files::{READ_BYTES, ReadBytes, ReadReply, STREAM_FILE_MAX};
use mu_front::host::{decode, encode};
use mu_front::limits::ARTIFACT_PAGE_BYTES;
use mu_front::text::markdown::Markdown;
use std::collections::{HashMap, HashSet};

/// A blob of an artifact, as this machine has it.
enum Held {
    Fetching,
    File(PathBuf),
    Failed(String),
}

/// The page of the shown document that is held: only this one, whatever the file's size.
pub(super) struct Reading {
    blob: String,
    mime: String,
    /// Where each part before the shown one starts, so Earlier Part goes back to it.
    pub(super) before: Vec<u64>,
    pub(super) page: Option<(Page, Markdown)>,
    failed: Option<String>,
    reading: bool,
}

#[derive(Default)]
pub(super) struct State {
    held: HashMap<String, Held>,
    pub(super) doc: Option<Reading>,
    /// The targets handed to the system's app.
    pub(super) opened: HashSet<String>,
    scroll: gpui::ScrollHandle,
    /// The question and option last highlighted, so a move of the highlight shows the pane again after it was closed.
    at: Option<(String, usize)>,
    /// The pane beside the session was closed for this question.
    closed: bool,
}

/// How the layout preference lays the strip's options out.
pub(super) fn flow(layout: AskLayout) -> StripFlow {
    match layout {
        AskLayout::Tile => StripFlow::Row,
        AskLayout::Beside => StripFlow::Column,
    }
}

impl SessionView {
    /// The agent runs on another machine, by the name its tile shows (the session holds no other fact about where
    /// its agent runs): its files are not here to open, and its blobs are fetched.
    pub(super) fn is_remote(&self) -> bool {
        self.host_name != mu_common::host::name()
    }

    /// The ask on screen has artifacts to show: its strip is drawn, with the artifact beside or over the transcript.
    pub(super) fn ask_with_artifacts(&self) -> bool {
        matches!(&self.dialogs.shown, Some(Dock::Ask(a)) if a.strip().is_some())
    }

    /// The preference changed (Settings): an ask on screen is laid out again.
    pub fn set_ask_layout(&mut self, layout: AskLayout, cx: &mut Context<Self>) {
        if self.ask_layout == layout {
            return;
        }
        self.ask_layout = layout;
        if let Some(Dock::Ask(a)) = self.dialogs.shown.as_mut() {
            a.set_strip(Some(flow(layout)));
        }
        self.artifacts.closed = false;
        cx.notify();
    }

    /// What the ask on screen needs, asked for or dropped: its blobs on this machine, and the shown document's page.
    pub(super) fn sync_artifacts(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, ArtifactKind)> = match &self.dialogs.shown {
            Some(Dock::Ask(a)) if a.strip().is_some() => a
                .question()
                .options
                .iter()
                .filter_map(|o| o.artifact.as_ref())
                .filter(|x| matches!(x.kind, ArtifactKind::Image | ArtifactKind::Document))
                .map(|x| (x.blob.clone(), x.kind))
                .collect(),
            _ => {
                if self.artifacts.held.is_empty() && self.artifacts.doc.is_none() && self.artifacts.opened.is_empty() {
                    return;
                }
                self.artifacts = State::default();
                return;
            }
        };
        for (blob, _) in &wanted {
            if !self.artifacts.held.contains_key(blob) {
                self.fetch_blob(blob.clone(), cx);
            }
        }
        let place = match &self.dialogs.shown {
            Some(Dock::Ask(a)) => a
                .select()
                .highlighted()
                .map(|i| (a.question().question.clone(), i))
                .or_else(|| self.artifacts.at.clone().filter(|(q, _)| *q == a.question().question)),
            _ => None,
        };
        if self.artifacts.at != place {
            self.artifacts.at = place;
            self.artifacts.closed = false;
        }
        let document = self.shown_option().and_then(|(_, _, x)| x).filter(|x| x.kind == ArtifactKind::Document);
        match document {
            Some(x) if matches!(self.artifacts.held.get(&x.blob), Some(Held::File(_))) => {
                if self.artifacts.doc.as_ref().is_none_or(|d| d.blob != x.blob) {
                    self.artifacts.scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                    self.artifacts.doc = Some(Reading {
                        blob: x.blob.clone(),
                        mime: x.mime_type.clone(),
                        before: Vec::new(),
                        page: None,
                        failed: None,
                        reading: false,
                    });
                    self.read_part(0, cx);
                }
            }
            _ => self.artifacts.doc = None,
        }
    }

    /// The blob on this machine: already in the store when the agent is here, else asked of its host and stored.
    fn fetch_blob(&mut self, blob: String, cx: &mut Context<Self>) {
        self.artifacts.held.insert(blob.clone(), Held::Fetching);
        let host = self.host.clone();
        let executor = cx.background_executor().clone();
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            let got = load_blob(&home, host.as_ref(), &blob, &executor).await;
            ux::gone::update(&this, cx, |this, cx| {
                if matches!(this.artifacts.held.get(&blob), Some(Held::Fetching)) {
                    this.artifacts.held.insert(blob, got.map_or_else(Held::Failed, Held::File));
                    this.sync_artifacts(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reads the part of the shown document that starts at byte `start`.
    fn read_part(&mut self, start: u64, cx: &mut Context<Self>) {
        let Some(doc) = self.artifacts.doc.as_mut() else { return };
        let Some(Held::File(file)) = self.artifacts.held.get(&doc.blob) else { return };
        doc.reading = true;
        let (blob, file) = (doc.blob.clone(), file.clone());
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let read = guard::spawn(&executor, move || read_page(&file, start, ARTIFACT_PAGE_BYTES)).await;
            ux::gone::update(&this, cx, |this, cx| {
                let scroll = this.artifacts.scroll.clone();
                let Some(doc) = this.artifacts.doc.as_mut().filter(|d| d.blob == blob) else { return };
                doc.reading = false;
                match read {
                    Ok(page) => {
                        let md = Markdown::new(as_markdown(&page.text, &doc.mime));
                        doc.page = Some((page, md));
                        doc.failed = None;
                        scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                    }
                    Err(e) => doc.failed = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The part of the shown document after the one on screen, or before it.
    pub(super) fn step_part(&mut self, later: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.artifacts.doc.as_mut().filter(|d| !d.reading) else { return };
        let Some((page, _)) = &doc.page else { return };
        let start = if later {
            if page.is_last() {
                return;
            }
            doc.before.push(page.start);
            page.end
        } else {
            match doc.before.pop() {
                Some(start) => start,
                None => return,
            }
        };
        self.read_part(start, cx);
        cx.notify();
    }

    pub(super) fn preview_artifact(&self, cx: &mut Context<Self>) -> bool {
        let Some((i, _, Some(a))) = self.shown_option() else { return false };
        if a.kind != ArtifactKind::Image || !matches!(self.artifacts.held.get(&a.blob), Some(Held::File(_))) {
            return false;
        }
        let image =
            ImageRef { mime: a.mime_type, bytes: a.bytes, data: format!("blob:sha256:{}", a.blob), blob: a.blob };
        cx.emit(SessionEvent::QuickLook { image, number: i + 1, block: None });
        true
    }

    /// Space and Shift+Space on a document: a screenful down or up, and at the end of the part the next or the
    /// previous part. Whether the key was the artifact's.
    pub(super) fn page_document(&mut self, later: bool, cx: &mut Context<Self>) -> bool {
        if self.artifacts.doc.is_none() {
            return false;
        }
        let scroll = &self.artifacts.scroll;
        let (offset, max) = (f32::from(scroll.offset().y), f32::from(scroll.max_offset().y).max(0.0));
        let height = f32::from(scroll.bounds().size.height).max(0.0);
        let at_end = if later { offset <= 0.5 - max } else { offset >= -0.5 };
        if at_end {
            self.step_part(later, cx);
            return true;
        }
        let to = if later { (offset - height * 0.9).max(-max) } else { (offset + height * 0.9).min(0.0) };
        scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(to)));
        cx.notify();
        true
    }

    /// Hands what an option's artifact names to the system's app: a web page, a file here, or a copy of a file of the
    /// agent's machine.
    pub(super) fn open_artifact(&mut self, a: Artifact, cx: &mut Context<Self>) {
        if a.is_url() {
            if !mu_front::open::web_page(&a.target) {
                return self.error(&format!("Cannot open {}", a.target));
            }
            cx.open_url(&a.target);
            return self.opened_artifact(a.target, cx);
        }
        self.open_file_target(a.target, true, cx);
    }

    pub(super) fn open_file_path(&mut self, path: &Path, source_cwd: Option<&Path>, cx: &mut Context<Self>) {
        let resolved = self
            .agent
            .home()
            .and_then(|home| path.to_str().and_then(|s| mu_common::paths::expand_tilde(s, Path::new(home))))
            .unwrap_or_else(|| source_cwd.unwrap_or(&self.cwd).join(path));
        self.open_file_target(resolved.to_string_lossy().into_owned(), false, cx);
    }

    fn open_file_target(&mut self, target: String, track: bool, cx: &mut Context<Self>) {
        if let Some(ext) = mu_front::open::never_opened(&target) {
            return self.error(&format!("Refusing to open a {ext} file; it would run"));
        }
        if !self.is_remote() {
            // The file as it is on disk now, symlinks resolved: what is checked is what is opened.
            let executor = cx.background_executor().clone();
            let opened = target.clone();
            cx.spawn(async move |this, cx| {
                let resolved = guard::spawn(&executor, move || mu_front::open::resolve_for_open(&target)).await;
                ux::gone::update(&this, cx, |this, cx| match resolved {
                    Ok(file) => {
                        hand_to_system(&file, cx);
                        if track {
                            this.opened_artifact(opened, cx);
                        }
                    }
                    Err(e) => {
                        this.error(&e);
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        let Some(host) = self.host.clone() else { return self.error("Not connected: the file cannot be read") };
        let (path, executor) = (PathBuf::from(&target), cx.background_executor().clone());
        let args = ReadBytes { path: path.clone(), max: STREAM_FILE_MAX };
        cx.spawn(async move |this, cx| {
            let read = decode::<ReadReply>(host.call(READ_BYTES, encode(&args)).await);
            let made = match read {
                Ok(reply) => {
                    let remote = path.clone();
                    guard::spawn(&executor, move || {
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(reply.data_b64)
                            .map_err(|e| format!("{}: {e}", remote.display()))?;
                        open::make_copy(&remote, &bytes)
                    })
                    .await
                }
                Err(e) => Err(format!("{}: {e}", path.display())),
            };
            ux::gone::update(&this, cx, |this, cx| match made {
                Ok(copy) => {
                    hand_to_system(&copy.file, cx);
                    this.opened.push(copy.dir);
                    if track {
                        this.opened_artifact(target, cx);
                    }
                }
                Err(e) => {
                    this.error(&e);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn opened_artifact(&mut self, target: String, cx: &mut Context<Self>) {
        self.artifacts.opened.insert(target);
        cx.notify();
    }

    /// The pane's X: the artifact is hidden until the highlight moves or the question changes.
    pub(super) fn close_artifact_pane(&mut self, cx: &mut Context<Self>) {
        self.artifacts.closed = true;
        cx.notify();
    }

    /// Whether layout B draws the pane now.
    pub(super) fn artifact_pane_open(&self) -> bool {
        self.ask_layout == AskLayout::Beside && self.ask_with_artifacts() && !self.artifacts.closed
    }

    /// The highlight moved to option `i` by a click on the switcher.
    pub(crate) fn highlight_option(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dock::Ask(a)) = self.dialogs.shown.as_mut() {
            a.select_mut().select_row(i);
        }
        self.settle(window, cx);
    }

    /// The page at `target` shows as already opened (a scene of the card's second state).
    #[cfg(feature = "shots")]
    pub fn scene_opened(&mut self, target: &str, cx: &mut Context<Self>) {
        self.opened_artifact(target.to_string(), cx);
    }

    /// The highlighted option of the ask on screen when it is a strip: its place, its label and its artifact.
    pub(super) fn shown_option(&self) -> Option<(usize, String, Option<Artifact>)> {
        let Some(Dock::Ask(a)) = &self.dialogs.shown else { return None };
        a.strip()?;
        // On Other or Skip the option last highlighted stays shown.
        let i = a.select().highlighted().or_else(|| {
            let (question, i) = self.artifacts.at.as_ref()?;
            (*question == a.question().question).then_some(*i)
        })?;
        let option = a.question().options.get(i)?;
        Some((i, option.label.clone(), option.artifact.clone()))
    }

    /// The part of the shown document on screen.
    fn shown_part(&self) -> Option<Part> {
        let (page, _) = self.artifacts.doc.as_ref()?.page.as_ref()?;
        Some(Part { from: page.start, to: page.end, size: page.size })
    }

    /// The artifact's pane or surface, as `Pane` draws it: built when this view notifies, not for every frame.
    pub(super) fn draw_artifact(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let weak: WeakEntity<Self> = cx.weak_entity();
        let shown = self.shown_option();
        let t = self.t.clone();
        let (title, caption, body) = match &shown {
            None => (String::new(), String::new(), artifact::surface(&t, &Shown::Nothing, None)),
            Some((_, label, None)) => (label.clone(), String::new(), artifact::surface(&t, &Shown::Nothing, None)),
            Some((_, label, Some(x))) => {
                let handlers = Handlers {
                    open: {
                        let (weak, x) = (weak.clone(), x.clone());
                        Rc::new(move |_, cx: &mut App| {
                            let x = x.clone();
                            ux::gone::update(&weak, cx, |this, cx| {
                                if x.kind == ArtifactKind::Image {
                                    this.preview_artifact(cx);
                                } else {
                                    this.open_artifact(x, cx);
                                }
                            });
                        })
                    },
                    earlier: {
                        let weak = weak.clone();
                        Rc::new(move |_, cx: &mut App| {
                            ux::gone::update(&weak, cx, |this, cx| this.step_part(false, cx))
                        })
                    },
                    later: {
                        let weak = weak.clone();
                        Rc::new(move |_, cx: &mut App| ux::gone::update(&weak, cx, |this, cx| this.step_part(true, cx)))
                    },
                };
                let a = &self.artifacts;
                let part = self.shown_part();
                let held = a.held.get(&x.blob);
                let on_host = self.host_name.as_str();
                let surface = match (x.kind, held) {
                    (ArtifactKind::Link, _) => {
                        let card = if a.opened.contains(&x.target) {
                            Card::Opened
                        } else if self.is_remote() && !x.is_url() {
                            Card::OnHost(on_host)
                        } else {
                            Card::Ready
                        };
                        artifact::surface(&t, &Shown::Link { artifact: x, card }, Some(&handlers))
                    }
                    (_, None | Some(Held::Fetching)) => {
                        artifact::surface(&t, &Shown::Loading("Loading…"), Some(&handlers))
                    }
                    (_, Some(Held::Failed(why))) => artifact::surface(&t, &Shown::Failed(why), Some(&handlers)),
                    (ArtifactKind::Image, Some(Held::File(file))) => {
                        artifact::surface(&t, &Shown::Image(file), Some(&handlers))
                    }
                    (ArtifactKind::Document, Some(Held::File(_))) => match a.doc.as_ref() {
                        Some(Reading { page: Some((_, md)), .. }) => artifact::surface(
                            &t,
                            &Shown::Document {
                                md,
                                part: part.unwrap_or(Part { from: 0, to: 0, size: 0 }),
                                scroll: &a.scroll,
                            },
                            Some(&handlers),
                        ),
                        Some(Reading { failed: Some(why), .. }) => {
                            artifact::surface(&t, &Shown::Failed(why), Some(&handlers))
                        }
                        _ => artifact::surface(&t, &Shown::Loading("Loading…"), Some(&handlers)),
                    },
                };
                (label.clone(), artifact::caption(x, part), surface)
            }
        };
        if self.ask_layout == AskLayout::Tile {
            return div().flex().flex_col().size_full().child(body).into_any_element();
        }
        // Beside the session: its own header, with the caption and the X.
        let weak: WeakEntity<Self> = cx.weak_entity();
        let close = ux::press::pressable_fill(
            "artifact-close",
            div().flex().items_center().justify_center().size(pt(metrics::CONTROL_H)),
            None,
            ux::press::KeyRoute::Nav("Esc cancels the question"),
            move |_, _, cx: &mut App| ux::gone::update(&weak, cx, |this, cx| this.close_artifact_pane(cx)),
        )
        .debug_selector(|| "artifact-close".to_string())
        .child(crate::views::icon(crate::views::Icon::X, ty::SUBHEADLINE, t.secondary));
        let trailing = div()
            .flex()
            .items_center()
            .gap(pt(metrics::STACK))
            .child(crate::views::small(&t).child(caption))
            .child(close);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(artifact::pane_header(&t, title, trailing))
            .child(body)
            .into_any_element()
    }

    /// The artifact surface for the tile's body (layout A) or the pane (layout B): a cached region of its own.
    pub(super) fn artifact_element(&self) -> impl IntoElement {
        Pane::element(&self.artifact_pane, StyleRefinement::default().flex_1().min_h_0().min_w_0().size_full())
    }

    /// The tile header's title and trailing part in layout A: the highlighted option's name, what its artifact is,
    /// and the switch between the options.
    pub(super) fn artifact_header(&self, cx: &mut Context<Self>) -> Option<(String, AnyElement)> {
        let Some(Dock::Ask(a)) = &self.dialogs.shown else { return None };
        let (at, label, x) = self.shown_option()?;
        let weak: WeakEntity<Self> = cx.weak_entity();
        let caption = x.map_or_else(String::new, |x| artifact::caption(&x, self.shown_part()));
        let on_select: crate::views::SegSelect = Rc::new(move |i, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |this, cx| this.highlight_option(i, window, cx));
        });
        Some((
            label,
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::STACK))
                .child(crate::views::small(&self.t).child(caption))
                .child(artifact::switcher(&self.t, a.question().options.len(), at, on_select))
                .into_any_element(),
        ))
    }

    /// What the tests read: the shown artifact's state in a word.
    #[cfg(test)]
    pub(crate) fn artifact_state(&self) -> String {
        let Some((_, label, x)) = self.shown_option() else { return "none".into() };
        let Some(x) = x else { return format!("{label}: nothing") };
        let held = match self.artifacts.held.get(&x.blob) {
            _ if x.kind == ArtifactKind::Link => "link".to_string(),
            None | Some(Held::Fetching) => "fetching".to_string(),
            Some(Held::Failed(e)) => format!("failed: {e}"),
            Some(Held::File(_)) => match (&self.artifacts.doc, x.kind) {
                (Some(Reading { page: Some((p, _)), .. }), ArtifactKind::Document) => {
                    format!("document {}..{} of {}", p.start, p.end, p.size)
                }
                (_, ArtifactKind::Document) => "reading".to_string(),
                _ => "image".to_string(),
            },
        };
        format!("{label}: {held}")
    }

    /// The pane beside the session is open (tests).
    #[cfg(test)]
    pub(crate) fn artifact_pane_shown(&self) -> bool {
        self.artifact_pane_open()
    }
}

/// The file goes to the system's app. A test window has no system: the files are recorded for the test to read.
#[cfg(not(test))]
fn hand_to_system(file: &Path, cx: &mut App) {
    cx.open_with_system(file);
}

#[cfg(test)]
thread_local! {
    pub(crate) static HANDED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
fn hand_to_system(file: &Path, _cx: &mut App) {
    HANDED.with(|h| h.borrow_mut().push(file.to_path_buf()));
}

/// Find a snapshot on this machine, or fetch it from the agent's host into the local store.
pub(super) async fn load_blob(
    home: &Home,
    host: Option<&HostProxy>,
    blob: &str,
    executor: &gpui::BackgroundExecutor,
) -> Result<PathBuf, String> {
    let (here, hash) = (home.clone(), blob.to_string());
    if let Some(file) = guard::spawn(executor, move || mu_base::image::blob_path_in(&here, &hash)).await {
        return Ok(file);
    }
    let host = host.ok_or_else(|| "Not connected, so the file cannot be fetched".to_string())?;
    fetch_from(home, host, blob, executor).await
}

/// The bytes of blob `blob` from the agent's host into this machine's store: its file.
async fn fetch_from(
    home: &Home,
    host: &HostProxy,
    blob: &str,
    executor: &gpui::BackgroundExecutor,
) -> Result<PathBuf, String> {
    let args = serde_json::to_value(ImageBytes { blob: blob.to_string() }).map_err(|e| e.to_string())?;
    let reply = host.call(IMAGE_BYTES, args).await?;
    let reply: ImageReply = serde_json::from_value(reply).map_err(|e| e.to_string())?;
    let (hash, home) = (blob.to_string(), home.clone());
    guard::spawn(executor, move || {
        let bytes = base64::engine::general_purpose::STANDARD.decode(reply.data_b64).map_err(|e| e.to_string())?;
        mu_base::image::store_blob_in(&home, &hash, &bytes).map_err(|e| format!("cannot keep the file: {e}"))?;
        mu_base::image::blob_path_in(&home, &hash).ok_or_else(|| "the file was not kept".to_string())
    })
    .await
}
