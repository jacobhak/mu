//! The dock: the session's one request, raised above the composer. Its question or title leads, its context and
//! reasons are meta lines, its choices are rows and its actions are buttons (Cancel leading, one primary trailing).
use super::{
    Icon, ViewCtx, button, card, icon, markdown, meta, mono, row, row_fg, separator, shortcut, small, text, ui,
};
use crate::data::{Approval, Choice, DocReview, QOption, Question, QuestionsReview, Request, ReviewAction};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};

/// The session's request docked above the composer; `None` when nothing waits.
pub fn dock(c: &ViewCtx) -> Option<AnyElement> {
    let t = c.t;
    let body = match c.s().request.as_ref()? {
        Request::Approval(a) => approval(c, a),
        Request::Question(q) => question(c, q),
        Request::QuestionsReview(r) => questions_review(c, r),
        Request::Review(r) => review(c, r),
    };
    // A waiting request takes the keys of a focused tile, so the dock carries the focus ring there. The border is
    // always drawn so focus never shifts the layout.
    Some(
        card(t)
            .m(px(metrics::PAD))
            .p(px(metrics::PAD))
            .gap(px(metrics::STACK))
            .min_h_0()
            .rounded(px(metrics::concentric(metrics::RADIUS, metrics::PAD)))
            .border_1()
            .border_color(if c.focused { t.focus_ring } else { gpui::transparent_black() })
            .child(body)
            .into_any_element(),
    )
}

/// The dialog's buttons, trailing: the leading ones, Cancel, then the primary for the selected choice. In an
/// unfocused tile the primary is drawn as a plain button, as macOS draws the default button of an inactive window.
fn footer(c: &ViewCtx, leading: &[&'static str], primary: Option<&'static str>) -> Div {
    let t = c.t;
    div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(px(metrics::STACK))
        .children(leading.iter().map(|l| button(t, *l, false)))
        .child(button(t, "Cancel", false))
        .children(primary.map(|p| button(t, p, c.focused)))
}

/// A pattern or a path reads as code (`git push *`, `~/code/mu`); prose ("until it ends") does not.
fn is_code(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '*' | '/' | '~'))
}

fn choice_row(c: &ViewCtx, body: &str, selected: bool, ch: &Choice) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut r =
        row(t, selected, c.focused).py(px(metrics::GRID)).child(div().flex_1().min_w_0().truncate().child(ch.label));
    // A choice that repeats the command says nothing new.
    if !ch.detail.is_empty() && ch.detail != body {
        let detail =
            if is_code(ch.detail) { mono(t).text_color(fg(t.secondary)) } else { small(t).text_color(fg(t.secondary)) };
        r = r.child(detail.flex_none().child(ch.detail));
    }
    r.child(shortcut(t, ch.key).text_color(fg(t.secondary)))
}

fn approval(c: &ViewCtx, a: &Approval) -> Div {
    let t = c.t;
    // The title is `tool: summary`; the summary is the command, which the card below shows once.
    let verb = a.title.split_once(':').map_or(a.title, |(verb, _)| verb);
    let mut head = div().flex().flex_col().child(text(t, ty::HEADLINE).child(verb));
    if let Some(from) = a.from {
        head = head.child(meta(t).child(format!("from {from}")));
    }
    head = head.child(meta(t).child(a.why));
    let command = card(t).p(px(metrics::PAD)).child(mono(t).child(a.body));
    let choices = div()
        .flex()
        .flex_col()
        .children(a.choices.iter().enumerate().map(|(i, ch)| choice_row(c, a.body, i == a.selected, ch)));
    let leading: &[&'static str] = if a.back { &["Back"] } else { &[] };
    let primary = a.choices.get(a.selected).map(|ch| ch.label);
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(head)
        .child(command)
        .child(choices)
        .child(footer(c, leading, primary))
}

fn option_row(c: &ViewCtx, i: usize, selected: bool, o: &QOption) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut name = div().flex().items_center().gap(px(metrics::GRID)).child(div().child(o.label));
    if o.recommended {
        name = name.child(small(t).text_color(fg(t.secondary)).child("Recommended"));
    }
    let mut label = div().flex_1().min_w_0().flex().flex_col().child(name);
    if !o.desc.is_empty() {
        label = label.child(small(t).text_color(fg(t.secondary)).child(o.desc));
    }
    row(t, selected, c.focused)
        .py(px(metrics::GRID))
        .child(label)
        .child(shortcut(t, &(i + 1).to_string()).text_color(fg(t.secondary)))
}

fn action_row(c: &ViewCtx, selected: bool, a: &ReviewAction) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    row(t, selected, c.focused)
        .py(px(metrics::GRID))
        .child(div().flex_1().min_w_0().truncate().child(a.label))
        .child(small(t).flex_none().text_color(fg(t.secondary)).child(a.detail))
        .child(shortcut(t, a.key).text_color(fg(t.secondary)))
}

/// A diff is a hunk or file header, or mostly `+` and `-` lines; its rows take the diff bands.
fn is_diff(src: &str) -> bool {
    let lines: Vec<&str> = src.lines().filter(|l| !l.trim().is_empty()).collect();
    let add = lines.iter().filter(|l| l.starts_with('+')).count();
    let del = lines.iter().filter(|l| l.starts_with('-')).count();
    lines.iter().any(|l| l.starts_with("@@") || l.starts_with("diff --git"))
        || (add > 0 && del > 0 && (add + del) * 2 >= lines.len())
}

/// The preview in a nested card, in mono.
fn preview_card(c: &ViewCtx, p: &'static str) -> Div {
    let t = c.t;
    let diff = is_diff(p);
    let lines = p.trim_end_matches('\n').lines().map(|l| {
        let band = match (diff, l.chars().next()) {
            (true, Some('+')) => Some(t.add_line),
            (true, Some('-')) => Some(t.del_line),
            _ => None,
        };
        div().w_full().when_some(band, |d, col| d.bg(col)).child(l)
    });
    card(t)
        .p(px(metrics::PAD))
        .gap(px(metrics::GRID))
        .child(small(t).child("Preview"))
        .child(mono(t).flex().flex_col().children(lines))
}

fn question(c: &ViewCtx, q: &Question) -> Div {
    let t = c.t;
    let mut head = div()
        .flex()
        .flex_col()
        .gap(px(metrics::GRID))
        .child(small(t).child(format!("Question {} of {} · {}", q.index, q.total, q.header)));
    if !q.context.is_empty() {
        head = head.child(meta(t).child(q.context));
    }
    head = head.child(text(t, ty::HEADLINE).child(q.question));
    let options = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .children(q.options.iter().enumerate().map(|(i, o)| option_row(c, i, i == q.selected, o)));
    // The highlighted option's preview sits beside the list (wireframe 3b).
    let preview = q.options.get(q.selected).and_then(|o| o.preview).map(|p| preview_card(c, p).flex_1().min_w_0());
    let body = div().flex().items_start().gap(px(metrics::STACK)).child(options).children(preview);
    div().flex().flex_col().gap(px(metrics::STACK)).child(head).child(body).child(footer(c, &["Back"], Some("Next")))
}

fn questions_review(c: &ViewCtx, r: &QuestionsReview) -> Div {
    let t = c.t;
    let mut list = div().flex().flex_col().gap(px(metrics::STACK));
    for (i, (question, answer)) in r.answers.iter().enumerate() {
        if i > 0 {
            list = list.child(separator(t));
        }
        list = list.child(
            div().flex().flex_col().gap(px(metrics::GRID)).child(meta(t).child(*question)).child(ui(t).child(*answer)),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(text(t, ty::HEADLINE).child(r.header))
        .child(list)
        .child(footer(c, &["Back"], Some("Submit")))
}

/// The model as a pop-up button: a fill control at control height with the name and a chevron.
fn model_control(t: &Theme, r: &DocReview) -> Div {
    let name = r.models.get(r.model).copied().unwrap_or_default();
    div().flex().items_center().gap(px(metrics::GRID)).child(small(t).child("Continue with")).child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(metrics::GRID))
            .h(px(metrics::CONTROL_H))
            .px(px(metrics::PAD))
            .rounded(px(metrics::RADIUS))
            .bg(t.fill)
            .child(ui(t).child(name))
            .child(icon(Icon::ChevronDown, ty::BODY, t.secondary)),
    )
}

fn review(c: &ViewCtx, r: &DocReview) -> Div {
    let t = c.t;
    // The document scrolls inside its card; the dock gives it what the tile leaves.
    let doc = card(t)
        .id(("review-doc-scroll", c.session))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(metrics::PAD))
        .child(markdown::render(t, &r.doc));
    let actions =
        div().flex().flex_col().children(r.actions.iter().enumerate().map(|(i, a)| action_row(c, i == r.selected, a)));
    let primary = r.actions.get(r.selected).map(|a| a.label);
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(text(t, ty::HEADLINE).child(r.title))
        .child(doc)
        .child(actions)
        .children((r.models.len() > 1).then(|| model_control(t, r)))
        .child(footer(c, &["Open in Tile"], primary))
}
