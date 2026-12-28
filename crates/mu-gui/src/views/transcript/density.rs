use super::*;
use gpui::{ClickEvent, DispatchPhase, HitboxBehavior, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum JobLayout {
    #[default]
    Natural,
    Card(f32),
    Preview(f32),
    Line,
    Chips,
    Count,
}

pub fn job_count(t: &Theme, count: usize) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .pr(pt(metrics::PAD))
        .child(icon(Icon::Loader, ty::BODY, t.accent))
        .child(small(t).child(format!("{count} active")))
        .debug_selector(|| "active-job-count".into())
}

impl JobLayout {
    pub fn fit(width: f32, height: f32, turn: f32, count: usize) -> Self {
        if count == 0 {
            return Self::Natural;
        }
        // Leave room for a prompt and the beginning of a reply even before either has been measured. A reply taller
        // than half the tile scrolls anyway: it never takes the jobs' half.
        let chat = turn.min(height / 2.0).max(ty::BODY.line * 7.0);
        let free = height - 2.0 * metrics::PAD - chat;
        let each = free / count as f32;
        let line = ty::CODE.line.max(ty::BODY.line) + 2.0 * metrics::GRID;
        let width = (width - 2.0 * metrics::PAD).min(metrics::PROSE_MAX_W);
        if each >= metrics::PARA_GAP + line + ty::CODE.line * 5.0 + ty::BODY.line * 3.0 && width >= 12.0 * ty::BODY.line
        {
            Self::Card(each.floor() - metrics::PARA_GAP)
        } else if each >= line + 2.0 * ty::CODE.line + 2.0 * metrics::STACK && width >= 10.0 * ty::BODY.line {
            Self::Preview(each.floor() - metrics::STACK)
        } else if each >= line + metrics::STACK && width >= 8.0 * ty::BODY.line {
            Self::Line
        } else if free >= line + metrics::STACK && width / count as f32 >= 5.0 * ty::BODY.line {
            Self::Chips
        } else {
            Self::Count
        }
    }

    /// Layout when the current turn alone is taller than the viewport: reserve most of it for the
    /// turn's tail so live jobs stay visible in tall tiles instead of collapsing straight to `Count`.
    pub fn fit_overflow(width: f32, height: f32, count: usize) -> Self {
        let usable = (height - 2.0 * metrics::PAD).max(0.0);
        Self::fit(width, height, usable * 0.65, count)
    }
}

pub(super) fn job_press(id: ElementId, card: Div, hover: Hsla, toggle: JobToggle) -> gpui::Stateful<Div> {
    type Press = Rc<Cell<Option<Point<Pixels>>>>;
    const DRAG_SLOP: f64 = 2.;

    // Text consumes the bubbling down event to protect transcript selection. Arm the card in capture instead.
    let state_id = press::child_id(id.clone(), "mouse-press");
    let mouse_toggle = toggle.clone();
    let mouse = gpui::canvas(
        move |bounds, window, _| {
            let press = window.with_global_id(state_id, |id, window| {
                window.with_element_state(id, |press: Option<Press>, _| {
                    let press = press.unwrap_or_else(|| Rc::new(Cell::new(None)));
                    (press.clone(), press)
                })
            });
            (window.insert_hitbox(bounds, HitboxBehavior::Normal), press)
        },
        move |_, (hitbox, press), window, _| {
            let (down, up_hitbox) = (press.clone(), hitbox.clone());
            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                    down.set((ev.click_count == 1 && hitbox.is_hovered(window)).then_some(ev.position));
                }
            });
            let drag = press.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, _| {
                if phase == DispatchPhase::Capture
                    && drag.get().is_some_and(|at| (at - ev.position).magnitude() > DRAG_SLOP)
                {
                    drag.set(None);
                }
            });
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && ev.button == MouseButton::Left
                    && let Some(at) = press.take()
                    && ev.click_count == 1
                    && up_hitbox.is_hovered(window)
                    && (at - ev.position).magnitude() <= DRAG_SLOP
                {
                    mouse_toggle(window, cx);
                    cx.stop_propagation();
                }
            });
        },
    );
    press::pressable_fill(
        id,
        card.relative().child(mouse.absolute().inset_0()),
        Some(hover),
        press::KeyRoute::Bind(&mu_front::keymap::TOGGLE_EXPANDED),
        move |ev, window, cx| {
            if !matches!(ev, ClickEvent::Mouse(_)) {
                toggle(window, cx);
            }
        },
    )
}

pub(super) fn compact(
    cx: &Cx<'_>,
    here: &Here,
    job: &LiveJob,
    layout: JobLayout,
    toggle: Option<JobToggle>,
) -> AnyElement {
    let t = cx.t;
    let status = cx.v.jobs.iter().find(|j| j.name == job.name);
    let bash = job.kind == JobKind::Bash;
    let select = job_text_select(cx, &job.name);
    let task = status.map_or("", |j| if bash || j.last.is_empty() { &j.task } else { &j.last });
    let color = if job.state == SubagentState::Running { t.accent } else { t.secondary };
    let mut head =
        div().flex().min_w_0().items_center().gap(pt(metrics::STACK)).child(icon(Icon::Loader, ty::BODY, color)).child(
            press::truncated(
                here.id("name"),
                markdown::selectable_text(t, ui(t), 1, &job.name, t.label, select.as_ref())
                    .debug_selector(|| "compact-job-name".into()),
                job.name.clone(),
            ),
        );
    if matches!(layout, JobLayout::Preview(_)) {
        head = head.child(
            small(t)
                .bg(color.opacity(0.12))
                .rounded(pt(metrics::RADIUS))
                .px(pt(metrics::GRID))
                .child(job.status().to_owned()),
        );
    }
    if layout == JobLayout::Line {
        head = head.child(press::truncated(
            here.id("activity"),
            markdown::selectable_mono(t, 2, &outline::single_line(task), t.text, select.as_ref()).flex_1(),
            task.to_string(),
        ));
    } else {
        head = head.child(div().flex_1());
    }
    head = head.child(meta(t).flex_none().child(job.seconds.clone()));
    let mut card = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::STACK))
        .py(pt(metrics::GRID))
        .bg(t.fill_faint)
        .rounded(pt(metrics::CARD_RADIUS))
        .child(head);
    if matches!(layout, JobLayout::Preview(_)) {
        let text = if bash { format!("$ {}", outline::single_line(task)) } else { outline::single_line(task) };
        let mut well =
            div().min_w_0().bg(t.well).rounded(pt(metrics::RADIUS)).px(pt(metrics::STACK)).child(press::truncated(
                here.id("command"),
                markdown::selectable_mono(t, 2, &text, t.text, select.as_ref())
                    .debug_selector(|| "compact-job-command".into()),
                task.to_string(),
            ));
        if bash && let Some(last) = cx.v.job_out.get(&job.name).and_then(|out| out.lines().next_back()) {
            well = well.child(press::truncated(
                here.id("tail"),
                markdown::selectable_mono(t, 3, last, t.secondary, select.as_ref())
                    .debug_selector(|| "compact-job-tail".into()),
                last.to_string(),
            ));
        }
        card = card.child(well);
    }
    if let Some(toggle) = toggle.filter(|_| bash && matches!(layout, JobLayout::Preview(_))) {
        return job_press(here.id("toggle"), card, t.fill, toggle).into_any_element();
    }
    card.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::JobLayout;

    #[test]
    fn a_long_reply_in_a_tall_tile_leaves_the_jobs_room_to_show() {
        let layout = JobLayout::fit(900., 1200., 5000., 2);
        assert!(matches!(layout, JobLayout::Card(_) | JobLayout::Preview(_)), "{layout:?}");
    }

    #[test]
    fn a_short_tile_still_collapses_the_jobs_to_a_count() {
        assert_eq!(JobLayout::fit(900., 150., 5000., 3), JobLayout::Count);
    }
}
