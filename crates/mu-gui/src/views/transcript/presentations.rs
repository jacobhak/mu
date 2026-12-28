use super::{Cx, Touch, text_select};
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use crate::views::{Icon, card, icon, markdown, meta, small};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ListAlignment, ListState, ObjectFit, div, img, list};
use mu_base::present::{Item, ItemKind, Presented, Segment};
use mu_front::block::BlockId;
use mu_front::limits::{PRESENT_PREVIEW_BYTES, PRESENT_READER_ROW_BYTES};
use mu_front::text::markdown::{Markdown, stable_prefix};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Picture {
    pub item: usize,
    pub embedded: Option<usize>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Request(pub BlockId, pub Asset);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Asset {
    Thumb(Picture),
    Original(Picture),
    Report { item: usize, expanded: bool },
}

pub(crate) enum Loaded {
    Picture(PathBuf),
    Report(Rc<Reader>),
    Failed(String),
}

#[derive(Default)]
pub(crate) struct State {
    pub waiting: HashSet<Request>,
    pub loaded: HashMap<Request, Loaded>,
    changed: HashMap<BlockId, u64>,
    pub readers_open: HashSet<BlockId>,
    pub wanted: RefCell<Vec<Request>>,
    pub preview: Option<Request>,
    pub epoch: u64,
}

impl State {
    pub fn reset(&mut self) {
        *self = Self { epoch: self.epoch + 1, ..Self::default() };
    }

    pub fn retain(&mut self, keep: impl Fn(BlockId) -> bool) {
        self.loaded.retain(|request, _| keep(request.0));
        self.waiting.retain(|request| keep(request.0));
        self.changed.retain(|id, _| keep(*id));
        self.readers_open.retain(|id| keep(*id));
        self.preview = self.preview.filter(|request| keep(request.0));
    }

    pub fn fold_reader(&mut self, id: BlockId, open: bool) {
        if open {
            self.readers_open.insert(id);
        } else {
            self.readers_open.remove(&id);
            let keep =
                |request: &Request| request.0 != id || !matches!(request.1, Asset::Report { expanded: true, .. });
            self.loaded.retain(|request, _| keep(request));
            self.waiting.retain(keep);
        }
    }

    pub fn revision(&self, id: BlockId) -> u64 {
        self.changed.get(&id).copied().unwrap_or(0)
    }

    pub fn changed(&mut self, id: BlockId) {
        *self.changed.entry(id).or_default() += 1;
    }

    fn want(&self, request: Request) {
        if !self.loaded.contains_key(&request) && !self.waiting.contains(&request) {
            self.wanted.borrow_mut().push(request);
        }
    }
}

enum Piece {
    Markdown(Markdown),
    Image { index: Option<usize>, alt: String },
}

pub(crate) struct Report(Vec<Piece>);

impl Report {
    pub fn parse(text: &str, images: &[mu_base::present::Embedded], expanded: bool) -> Self {
        let mut pieces = Vec::new();
        let mut left = PRESENT_PREVIEW_BYTES;
        for part in mu_base::present::segments(text, images) {
            if !expanded && left == 0 {
                break;
            }
            match part {
                Segment::Markdown { text } if !expanded => {
                    let cut = cut_at(&text, left);
                    pieces.push(Piece::Markdown(Markdown::new(&text[..cut])));
                    left = if cut < text.len() { 0 } else { left - cut };
                }
                Segment::Markdown { text } => {
                    let mut rest = text.as_str();
                    while !rest.is_empty() {
                        let cut = cut_at(rest, PRESENT_READER_ROW_BYTES);
                        pieces.push(Piece::Markdown(Markdown::new(&rest[..cut])));
                        rest = &rest[cut..];
                    }
                }
                Segment::Image { image, mut alt, .. } => {
                    let limit = if expanded { PRESENT_READER_ROW_BYTES } else { left };
                    alt.truncate(alt.floor_char_boundary(limit));
                    let alt = mu_base::text::sanitize(&alt).into_owned();
                    left = if image.is_some() { 0 } else { left.saturating_sub(alt.len().max(1)) };
                    pieces.push(Piece::Image { index: image, alt });
                }
            }
        }
        Self(pieces)
    }
}

fn cut_at(text: &str, limit: usize) -> usize {
    if text.len() <= limit {
        return text.len();
    }
    let end = text.floor_char_boundary(limit);
    let stable = stable_prefix(&text[..end]);
    if stable == 0 { end } else { stable }
}

pub(crate) struct Reader {
    report: Report,
    list: ListState,
}

impl Reader {
    pub fn new(report: Report) -> Self {
        let list = ListState::new(report.0.len(), ListAlignment::Top, gpui::px(metrics::ROW_H));
        Self { report, list }
    }
}

/// One line of an item's or the notes' text. `select` is that item's (or the notes') own part of the block's
/// selection, numbered in drawing order: title, caption, then report pieces.
fn selectable(t: &Theme, el: Div, section: usize, text: &str, select: Option<&markdown::TextSelect>) -> Div {
    let select = select.map(|s| s.part(section));
    markdown::selectable_text(t, el, 1, text, t.secondary, select.as_ref())
}

pub(super) fn view(cx: &Cx<'_>, id: BlockId, record: &Presented, expanded: bool) -> Div {
    let t = cx.t;
    let select = text_select(cx, id);
    let mut col = div().min_w_0().flex().flex_col().gap(pt(metrics::GRID));
    let mut gallery = None::<Div>;
    for (i, item) in record.items.iter().enumerate() {
        let address = Picture { item: i, embedded: None };
        match item.kind {
            ItemKind::Image => {
                let select = select.as_ref().map(|s| s.part(i));
                let select = select.as_ref();
                let pic = PictureView::new(cx, id, address);
                let tile = card(t)
                    .min_w_0()
                    .w(pt(2.0 * metrics::THUMB))
                    .max_w_full()
                    .p(pt(metrics::GRID))
                    .gap(pt(metrics::STACK))
                    .child(pic.draw(t, &item.title, 0))
                    .child(selectable(t, meta(t), 0, &item.title, select))
                    .when(!item.caption.is_empty(), |d| d.child(selectable(t, small(t), 1, &item.caption, select)));
                gallery =
                    Some(gallery.take().unwrap_or_else(|| div().flex().flex_wrap().gap(pt(metrics::GRID))).child(tile));
            }
            ItemKind::Report => {
                let select = select.as_ref().map(|s| s.part(i));
                col = col.children(gallery.take()).child(report_view(cx, id, i, item, expanded, select));
            }
        }
    }
    let notes = select.map(|s| s.part(record.items.len()));
    col.children(gallery)
        .children(record.notes.iter().enumerate().map(|(i, note)| selectable(t, small(t), i, note, notes.as_ref())))
}

fn report_view(
    cx: &Cx<'_>,
    block: BlockId,
    index: usize,
    item: &Item,
    expanded: bool,
    select: Option<markdown::TextSelect>,
) -> Div {
    let t = cx.t;
    let request = Request(block, Asset::Report { item: index, expanded });
    cx.st.presented.want(request);
    let surface =
        match cx.st.presented.loaded.get(&request) {
            Some(Loaded::Report(reader)) => {
                let visible: Vec<_> = if expanded {
                    (0..item.images.len()).collect()
                } else {
                    reader
                        .report
                        .0
                        .iter()
                        .filter_map(|piece| match piece {
                            Piece::Image { index, .. } => *index,
                            _ => None,
                        })
                        .collect()
                };
                let pictures = visible
                    .into_iter()
                    .map(|n| (n, PictureView::new(cx, block, Picture { item: index, embedded: Some(n) })))
                    .collect();
                if expanded {
                    let (reader, t, select) = (reader.clone(), t.clone(), select.clone());
                    div()
                        .min_w_0()
                        .w_full()
                        .h(pt(3.0 * metrics::THUMB))
                        .debug_selector(|| "present-report-reader".into())
                        .child(
                            list(reader.list.clone(), move |i, _, _| {
                                let select = select.as_ref().map(|s| s.part(2 + i));
                                div()
                                    .min_w_0()
                                    .w_full()
                                    .pb(pt(metrics::GRID))
                                    .debug_selector(move || format!("present-report-part-{i}"))
                                    .child(draw_piece(&t, &reader.report.0[i], i, &pictures, select))
                                    .into_any_element()
                            })
                            .size_full(),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .gap(pt(metrics::GRID))
                        .debug_selector(|| "present-report-opening".into())
                        .children(reader.report.0.iter().enumerate().map(|(i, piece)| {
                            draw_piece(t, piece, i, &pictures, select.as_ref().map(|s| s.part(2 + i)))
                        }))
                        .into_any_element()
                }
            }
            Some(Loaded::Failed(why)) => small(t).child(format!("Report unavailable: {why}")).into_any_element(),
            _ => small(t).child("Loading report…").into_any_element(),
        };
    let select = select.as_ref();
    card(t)
        .min_w_0()
        .p(pt(metrics::PAD))
        .gap(pt(metrics::GRID))
        .child(selectable(t, meta(t), 0, &item.title, select))
        .when(!item.caption.is_empty(), |d| d.child(selectable(t, small(t), 1, &item.caption, select)))
        .child(surface)
}

fn draw_piece(
    t: &Theme,
    piece: &Piece,
    position: usize,
    pictures: &HashMap<usize, PictureView>,
    select: Option<markdown::TextSelect>,
) -> AnyElement {
    match piece {
        Piece::Markdown(md) => {
            let style = markdown::Style { linked: false, muted: false, refs: None };
            markdown::view_selectable(t, md, style, select, None)
        }
        Piece::Image { index, alt } => {
            let label = if alt.is_empty() { "Report illustration" } else { alt };
            let col = div().flex().flex_col().min_w_0().gap(pt(metrics::STACK));
            match index.and_then(|n| pictures.get(&n)) {
                Some(pic) => col
                    .child(div().w(pt(2.0 * metrics::THUMB)).max_w_full().child(pic.draw(t, label, position)))
                    .when(!alt.is_empty(), |d| {
                        d.child(markdown::selectable_text(t, small(t), 1, alt, t.secondary, select.as_ref()))
                    })
                    .into_any_element(),
                None => col
                    .child(markdown::selectable_text(t, small(t), 1, alt, t.secondary, select.as_ref()))
                    .into_any_element(),
            }
        }
    }
}

struct PictureView {
    block: BlockId,
    address: Picture,
    pointer: Option<super::Pointer>,
    file: Option<PathBuf>,
    status: Option<&'static str>,
}

impl PictureView {
    fn new(cx: &Cx<'_>, block: BlockId, address: Picture) -> Self {
        let thumb = Request(block, Asset::Thumb(address));
        let original = Request(block, Asset::Original(address));
        cx.st.presented.want(thumb);
        let shown = cx.st.presented.loaded.get(&thumb);
        let status = if cx.st.presented.preview == Some(original) && cx.st.presented.waiting.contains(&original) {
            Some("Loading original…")
        } else if matches!(cx.st.presented.loaded.get(&original), Some(Loaded::Failed(_))) {
            Some("Original unavailable")
        } else if matches!(shown, Some(Loaded::Failed(_))) {
            Some("Thumbnail unavailable")
        } else {
            None
        };
        Self {
            block,
            address,
            pointer: cx.st.pointer.clone(),
            file: match shown {
                Some(Loaded::Picture(file)) => Some(file.clone()),
                _ => None,
            },
            status,
        }
    }

    fn draw(&self, t: &Theme, title: &str, position: usize) -> Div {
        let frame = div()
            .w_full()
            .h(pt(metrics::THUMB))
            .overflow_hidden()
            .rounded(pt(metrics::RADIUS))
            .bg(t.fill)
            .flex()
            .items_center()
            .justify_center();
        let picture = match &self.file {
            Some(file) => frame
                .child(img(file.clone()).size_full().object_fit(ObjectFit::Contain))
                .debug_selector(|| "present-picture-loaded".into()),
            None => frame.child(icon(Icon::Image, ty::TITLE2, t.tertiary)),
        };
        let frame = match &self.pointer {
            Some(pointer) => {
                let (pointer, block, address) = (pointer.clone(), self.block, self.address);
                let id = press::child_id(
                    press::item_id2("present-picture", block.0 as usize, address.item),
                    position.to_string(),
                );
                press::tip(
                    press::pressable_fill(
                        id,
                        div().w_full().child(picture).debug_selector(move || {
                            if address.embedded.is_some() { "present-illustration" } else { "present-image" }.into()
                        }),
                        None,
                        press::KeyRoute::Bind(&mu_front::keymap::REPLY_QUICK_LOOK),
                        move |_, window, cx| pointer(Touch::PresentImage(block, address), window, cx),
                    ),
                    format!("Open {title}"),
                )
                .into_any_element()
            }
            None => picture.into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .child(frame)
            .children(self.status.map(|status| small(t).child(status)))
    }
}
