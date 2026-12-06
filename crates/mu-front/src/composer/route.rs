//! Where a submitted input goes: a wizard, a shell command, a slash command or the agent. The UI
//! runs the route; nothing here touches the app.

use mu_base::message::UserInput;

/// How a prompt reaches the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// No turn is running: it starts one.
    Prompt,
    /// A turn is running: the prompt steers it.
    Steer,
    /// A turn is running and the prompt waits for it to end.
    FollowUp,
}

pub fn delivery(running: bool, follow_up: bool) -> Delivery {
    match (running, follow_up) {
        (false, _) => Delivery::Prompt,
        (true, true) => Delivery::FollowUp,
        (true, false) => Delivery::Steer,
    }
}

/// What the UI knows that routing depends on.
#[derive(Clone, Copy, Debug)]
pub struct RouteCx {
    /// An `/mcp add` wizard is collecting answers: text lines go to it.
    pub wizard: bool,
    /// A model is chosen: without one only commands run.
    pub model_chosen: bool,
    pub running: bool,
    /// A queued follow-up, not a prompt to steer with.
    pub follow_up: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route {
    /// A line for the wizard.
    Wizard(String),
    /// Blank: nothing to send.
    Nothing,
    /// A prompt with no model to send it to; it goes back to the composer.
    NoModel(UserInput),
    /// `!cmd` (`include`: the output goes to the agent) or `!!cmd`.
    Bash { cmd: String, include: bool },
    /// The text after the `/`.
    Slash(String),
    /// A prompt for the agent. `observe` is its text, for the prediction plugin to learn from.
    Send { input: UserInput, delivery: Delivery, observe: Option<String> },
}

pub fn route(mut input: UserInput, cx: &RouteCx) -> Route {
    if cx.wizard && input.images.is_empty() {
        return Route::Wizard(input.text.trim().to_string());
    }
    input.text = input.text.trim().to_string();
    if input.text.is_empty() && input.images.is_empty() {
        return Route::Nothing;
    }
    let mut observe = None;
    if input.images.is_empty() {
        let t = input.text.as_str();
        if !t.starts_with(['/', '!']) && !cx.model_chosen {
            return Route::NoModel(input);
        }
        if let Some(cmd) = t.strip_prefix("!!") {
            return Route::Bash { cmd: cmd.trim().to_string(), include: false };
        }
        if let Some(cmd) = t.strip_prefix('!') {
            return Route::Bash { cmd: cmd.trim().to_string(), include: true };
        }
        if let Some(cmd) = t.strip_prefix('/') {
            return Route::Slash(cmd.to_string());
        }
        observe = Some(t.to_string());
    }
    Route::Send { input, delivery: delivery(cx.running, cx.follow_up), observe }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> RouteCx {
        RouteCx { wizard: false, model_chosen: true, running: false, follow_up: false }
    }

    fn go(text: &str, cx: RouteCx) -> Route {
        route(UserInput::from(text), &cx)
    }

    #[test]
    fn a_prefix_picks_the_route() {
        assert_eq!(go("  ", cx()), Route::Nothing);
        assert_eq!(go("!!  ls -l ", cx()), Route::Bash { cmd: "ls -l".into(), include: false });
        assert_eq!(go("!ls", cx()), Route::Bash { cmd: "ls".into(), include: true });
        assert_eq!(go("/model @fast", cx()), Route::Slash("model @fast".into()));
    }

    #[test]
    fn a_prompt_starts_steers_or_follows_up_by_whether_a_turn_runs() {
        let sent = |r| match r {
            Route::Send { delivery, observe, .. } => (delivery, observe),
            other => panic!("{other:?}"),
        };
        assert_eq!(sent(go(" hi ", cx())), (Delivery::Prompt, Some("hi".into())));
        assert_eq!(sent(go("hi", RouteCx { running: true, ..cx() })).0, Delivery::Steer);
        assert_eq!(sent(go("hi", RouteCx { running: true, follow_up: true, ..cx() })).0, Delivery::FollowUp);
        assert_eq!(sent(go("hi", RouteCx { follow_up: true, ..cx() })).0, Delivery::Prompt);
    }

    #[test]
    fn without_a_model_only_commands_run() {
        let none = RouteCx { model_chosen: false, ..cx() };
        assert_eq!(go(" hi", none), Route::NoModel("hi".into()));
        assert_eq!(go("/login", none), Route::Slash("login".into()));
        assert!(matches!(go("!ls", none), Route::Bash { .. }));
    }

    #[test]
    fn the_wizard_takes_text_lines_but_not_inputs_with_images() {
        let wiz = RouteCx { wizard: true, ..cx() };
        assert_eq!(go(" npx -y x ", wiz), Route::Wizard("npx -y x".into()));
        assert_eq!(go("", wiz), Route::Wizard(String::new()));
        let img = UserInput {
            text: "[Image #1]".into(),
            images: vec![mu_base::message::Image {
                data: "QUJD".into(),
                mime_type: "image/png".into(),
                ..Default::default()
            }],
            command: None,
        };
        let Route::Send { observe, .. } = route(img, &wiz) else { panic!() };
        assert_eq!(observe, None, "a prompt with images is not observed");
    }
}
