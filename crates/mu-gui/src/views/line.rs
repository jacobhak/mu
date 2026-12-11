//! A one-line text field that edits like a native one: the engine behind the composer (`input.rs`) in its single
//! line mode. Paste, selection by keys and pointer, an input method's composition, and word and line deletion
//! are its own. The view that owns a field mirrors its text into its model on `LineEvent::Changed`.

use super::composer::input;
use crate::theme::{Theme, metrics};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, Focusable, Render, Subscription, Window, div};
use gpui_component::input::{Input, InputEvent, InputState};

pub enum LineEvent {
    /// The text is now this.
    Changed(String),
    /// Return was pressed.
    Enter,
}

pub struct Line {
    state: Entity<InputState>,
    t: Theme,
    /// No box of its own: the field sits in a row that draws one (the palette's query).
    bare: bool,
    _sub: Subscription,
}

impl EventEmitter<LineEvent> for Line {}

impl Line {
    pub fn new(t: &Theme, placeholder: &str, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = placeholder.to_string();
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if !text.is_empty() {
            state.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
        }
        let _sub = cx.subscribe_in(&state, window, |_, state, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => cx.emit(LineEvent::Changed(state.read(cx).value().to_string())),
            InputEvent::PressEnter { .. } => cx.emit(LineEvent::Enter),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        });
        Self { state, t: t.clone(), bare: false, _sub }
    }

    /// The field without its box: just the text and the caret.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
    }

    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        self.t = t;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = self.state.read(cx).focus_handle(cx);
        handle.focus(window, cx);
    }

    pub fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.state.read(cx).focus_handle(cx)
    }

    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.state.read(cx).focus_handle(cx).is_focused(window)
    }
}

impl Render for Line {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.t;
        input::sync_theme(t, cx);
        let focused = self.focused(window, cx);
        let input = div().flex_1().min_w_0().child(Input::new(&self.state).appearance(false).bordered(false));
        if self.bare {
            return div().flex().items_center().min_w_0().child(input);
        }
        div()
            .flex()
            .items_center()
            .min_w_0()
            .h(pt(metrics::CONTROL_H))
            .px(pt(metrics::GRID))
            .rounded(pt(metrics::RADIUS))
            .bg(t.fill)
            .border_1()
            .border_color(if focused { t.focus_ring } else { gpui::transparent_black() })
            .child(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_field_takes_typed_text_and_the_native_editing_keys(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (line, vcx) = cx.add_window_view(|window, cx| {
            let line = Line::new(&Theme::build(0), "Find", "", window, cx);
            line.focus(window, cx);
            line
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.simulate_input("zz");
        assert_eq!(line.read_with(vcx, |l, cx| l.text(cx)), "zz");
    }
}
