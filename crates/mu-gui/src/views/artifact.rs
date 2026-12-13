//! The artifact of an ask's highlighted option, at full size: a picture, a document, or the card that hands a page or
//! another file to the system's app. It is drawn in the session's tile (layout A, in place of the transcript) or in a
//! pane beside it (layout B); the question's decision strip is `request.rs`.

use super::markdown;
use super::{Icon, button, card, icon, meta, mono, segmented_click, small, text, ui};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{copy, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{App, Div, ObjectFit, ScrollHandle, Window, div, img};
use mu_base::events::{Artifact, ArtifactKind};
use mu_front::text::markdown::Markdown;
use std::path::Path;
use std::rc::Rc;

/// The most options the switcher has a letter for.
pub const LETTERS: [&str; 9] = ["A", "B", "C", "D", "E", "F", "G", "H", "I"];

/// Which bytes of a document are on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub from: u64,
    pub to: u64,
    pub size: u64,
}

impl Part {
    pub fn first(&self) -> bool {
        self.from == 0
    }

    pub fn last(&self) -> bool {
        self.to >= self.size
    }
}

/// What a link's card says of itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card<'a> {
    /// The Open button works.
    Ready,
    /// It was opened: the button stays, and says so.
    Opened,
    /// The file is on another machine, named `host`; the button opens a copy.
    OnHost(&'a str),
}

/// What the surface shows.
pub enum Shown<'a> {
    /// The highlighted option has no artifact.
    Nothing,
    /// The bytes are on their way, or the page is being read.
    Loading(&'static str),
    Failed(&'a str),
    Image(&'a Path),
    Document {
        md: &'a Markdown,
        part: Part,
        scroll: &'a ScrollHandle,
    },
    Link {
        artifact: &'a Artifact,
        card: Card<'a>,
    },
}

/// What a control of the surface does when pressed.
pub type Act = Rc<dyn Fn(&mut Window, &mut App)>;

/// What the surface's controls do. A surface drawn with none is not clickable.
#[derive(Clone)]
pub struct Handlers {
    pub open: Act,
    pub earlier: Act,
    pub later: Act,
}

/// The line under an option's name in the header: what the artifact is.
pub fn caption(a: &Artifact, part: Option<Part>) -> String {
    match (a.kind, part) {
        (ArtifactKind::Image, _) => format!("Image · {}", copy::bytes(a.bytes)),
        (ArtifactKind::Document, Some(p)) if !(p.first() && p.last()) => {
            format!("Document · {}–{} of {}", copy::bytes(p.from), copy::bytes(p.to), copy::bytes(p.size))
        }
        (ArtifactKind::Document, _) => format!("Document · {}", copy::bytes(a.bytes)),
        (ArtifactKind::Link, _) if a.is_url() => "Page · opens in the browser".to_string(),
        (ArtifactKind::Link, _) => "File · opens in its app".to_string(),
    }
}

/// The A, B, C… switch: which option's artifact is up. A letter is the option's, and the highlight follows the click.
pub fn switcher(t: &Theme, options: usize, selected: usize, on_select: super::SegSelect) -> Div {
    segmented_click(
        t,
        &LETTERS[..options.min(LETTERS.len())],
        selected,
        |_| press::KeyRoute::Nav("Use Move Up or Move Down in the question to highlight its option"),
        on_select,
    )
}

/// A pane's header: its title, and whatever trails.
pub fn pane_header(t: &Theme, title: impl Into<gpui::SharedString>, trailing: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::STACK))
        .min_h(pt(metrics::CONTROL_H + metrics::STACK))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .border_b_1()
        .border_color(t.separator)
        .child(ui(t).flex_1().min_w_0().font_weight(ty::BODY.emphasized).child(title.into()))
        .child(trailing)
}

fn well(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .m(pt(metrics::PAD))
        .rounded(pt(metrics::RADIUS))
        .bg(t.well)
        .debug_selector(|| "artifact-surface".to_string())
}

fn centred(t: &Theme, line: &str) -> Div {
    well(t).items_center().justify_center().child(meta(t).child(line.to_string()))
}

/// The artifact's own surface.
pub fn surface(t: &Theme, shown: &Shown<'_>, handlers: Option<&Handlers>) -> Div {
    match shown {
        Shown::Nothing => centred(t, "This option has nothing to look at"),
        Shown::Loading(what) => centred(t, what),
        Shown::Failed(why) => centred(t, why),
        Shown::Image(file) => {
            let picture = div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(img(file.to_path_buf()).absolute().size_full().object_fit(ObjectFit::Contain));
            let frame = well(t).p(pt(metrics::PAD));
            let Some(h) = handlers else { return frame.child(picture) };
            let open = h.open.clone();
            let picture = press::pressable_fill(
                "artifact-image",
                picture,
                None,
                press::KeyRoute::Nav("Space"),
                move |_, window, cx| open(window, cx),
            );
            frame.child(press::tip(picture, "Quick Look (Space)"))
        }
        Shown::Document { md, part, scroll } => document(t, md, *part, scroll, handlers),
        Shown::Link { artifact, card } => open_card(t, artifact, *card, handlers),
    }
}

fn document(t: &Theme, md: &Markdown, part: Part, scroll: &ScrollHandle, handlers: Option<&Handlers>) -> Div {
    let body = div()
        .id("artifact-document")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p(pt(metrics::PAD_WIDE))
        .child(div().w_full().max_w(pt(metrics::PROSE_MAX_W)).mx_auto().child(markdown::view_web_only(t, md)));
    let mut surface = well(t).child(body);
    if !(part.first() && part.last()) {
        let step = |label: &'static str, id: &'static str, enabled: bool, on: Option<Act>| {
            // gate: allow(raw-button) part navigation is Space/Shift+Space, and the buttons are not a choice
            let el = button(t, label, false);
            match on.filter(|_| enabled) {
                Some(on) => press::pressable_fill(
                    id,
                    el,
                    None,
                    press::KeyRoute::Nav("Space / Shift+Space at the end of a part"),
                    move |_, window, cx| on(window, cx),
                )
                .debug_selector(move || id.to_string())
                .into_any_element(),
                None => press::disabled(t, id, el).into_any_element(),
            }
        };
        surface = surface.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(pt(metrics::STACK))
                .px(pt(metrics::PAD))
                .py(pt(metrics::GRID))
                .border_t_1()
                .border_color(t.separator)
                .child(small(t).flex_1().child(format!(
                    "{}–{} of {}",
                    copy::bytes(part.from),
                    copy::bytes(part.to),
                    copy::bytes(part.size)
                )))
                .child(step("Previous Part", "artifact-earlier", !part.first(), handlers.map(|h| h.earlier.clone())))
                .child(step("Next Part", "artifact-later", !part.last(), handlers.map(|h| h.later.clone()))),
        );
    }
    surface
}

/// The card of a page or file the app does not show: its name, where it is, and the button that opens it.
fn open_card(t: &Theme, a: &Artifact, state: Card<'_>, handlers: Option<&Handlers>) -> Div {
    let label = match (a.is_url(), state) {
        (true, _) => "Open in Browser",
        (false, Card::OnHost(_)) => "Open a Copy",
        (false, Card::Ready | Card::Opened) => "Open",
    };
    // gate: allow(raw-button) a lone button, opened by `o`
    let button = button(t, label, false);
    let button = match handlers {
        Some(h) => {
            let open = h.open.clone();
            press::pressable_fill("artifact-open", button, None, press::KeyRoute::Nav("o"), move |_, window, cx| {
                open(window, cx)
            })
            .debug_selector(|| "artifact-open".to_string())
            .into_any_element()
        }
        None => button.into_any_element(),
    };
    let status = match state {
        Card::Opened => Some(
            small(t)
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(icon(Icon::Check, ty::SUBHEADLINE, t.ok))
                .child(if a.is_url() { "Opened in browser" } else { "Opened" }),
        ),
        Card::OnHost(host) => Some(small(t).flex().items_center().child(format!("On {host}"))),
        Card::Ready => None,
    };
    well(t).items_center().justify_center().child(
        card(t)
            .flex()
            .flex_col()
            .items_center()
            .w(pt(metrics::PALETTE_W - 120.0))
            .max_w_full()
            .p(pt(metrics::PAD_WIDE))
            .gap(pt(metrics::PAD))
            .child(icon(if a.is_url() { Icon::ExternalLink } else { Icon::FileText }, ty::TITLE2, t.secondary))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .max_w_full()
                    .child(text(t, ty::TITLE3).child(a.name().to_string()))
                    .children((a.name() != a.target).then(|| mono(t).text_color(t.secondary).child(a.target.clone()))),
            )
            .child(button)
            .children(status),
    )
}
