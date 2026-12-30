//! The shell, headless: the palette, the views, the floating panel, a session's list in the palette, and a layout's
//! round trip. Each window action runs through `act`, which dispatches the `Run` the keymap would dispatch for its
//! key (GPUI's test dispatch does not resolve the window's bindings here); typed text goes through the key path. The
//! sessions are made without starting an agent.

use super::*;
use crate::bridge::{SessionIn, SessionOut};
use crate::keys::Run;
use crate::notify::Badge;
use crate::palette::{Item, Kind, Mode};
use crate::session::SessionEvent;
use gpui::{Entity, TestAppContext, VisualTestContext};
use mu_base::config::MuNotify;
use mu_base::events::AgentEvent;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_front::host::sessions::{Remote, SourceRow};
use mu_front::keymap::Keymap;
use std::time::Duration;
use tokio::sync::oneshot;

fn options() -> AgentOptions {
    AgentOptions {
        show_thinking: true,
        smooth: false,
        fold: Fold::Folded,
        notify: MuNotify::default(),
        draft: DraftSettings::default(),
        gui: mu_base::config::MuGui::default(),
    }
}

/// A shell whose local host answers nothing: a real host process would wake the test's tasks from the shared I/O
/// thread, which the test scheduler rejects.
fn shell_without_host(opts: AgentOptions, window: &mut Window, cx: &mut Context<Shell>) -> Shell {
    let mut shell = Shell::new(
        Rc::new(Keymap::defaults()),
        Theme::build(0),
        opts,
        crate::layouts::Layouts::empty(),
        mu_common::paths::Home::from_env(),
        window,
        cx,
    );
    shell.hosts.insert(mu_common::host::name(), HostConn::closed());
    shell
}

struct ComponentInit;
impl gpui::Global for ComponentInit {}

fn init_components(cx: &mut TestAppContext) {
    cx.update(|cx| {
        if !cx.has_global::<ComponentInit>() {
            gpui_component::init(cx);
            cx.set_global(ComponentInit);
        }
    });
}

fn setup(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    init_components(cx);
    cx.add_window_view(|window, cx| shell_without_host(options(), window, cx))
}

/// Runs the action `ctx`/`name` on the focused element, as the key bound to it would.
fn act(vcx: &mut VisualTestContext, ctx: &'static str, name: &'static str) {
    vcx.update(|window, cx| window.dispatch_action(Box::new(Run { ctx, name }), cx));
    vcx.run_until_parked();
}

/// A new tab whose one tile shows a new session (no agent is started).
fn session_tab(shell: &Entity<Shell>, vcx: &mut VisualTestContext) -> SessionKey {
    let key = shell.update_in(vcx, |s, window, cx| {
        let key = s.new_session(window, cx);
        s.tabs.push(Tab::new(ViewKind::Session(key)));
        s.active = s.tabs.len() - 1;
        s.after_change(window, cx);
        key
    });
    // The window draws the new tab, so its focus is in the dispatch tree the keys go through.
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key
}

fn session_of(shell: &Entity<Shell>, vcx: &mut VisualTestContext, key: SessionKey) -> Entity<SessionView> {
    shell.read_with(vcx, |s, _| s.sessions[&key].clone())
}

/// The session asks to run `title`. The answer is kept (a dropped one would close the dock).
fn request(shell: &Entity<Shell>, vcx: &mut VisualTestContext, key: SessionKey, title: &str) {
    let request = ApprovalRequest {
        tool: "bash".into(),
        call_id: title.into(),
        title: format!("bash: {title}"),
        reason: "not covered by your rules (mode: ask)".into(),
        body: title.into(),
        from: None,
        grant: None,
        models: Vec::new(),
        secret: None,
    };
    let (reply, answer) = oneshot::channel::<ApprovalDecision>();
    std::mem::forget(answer);
    let view = session_of(shell, vcx, key);
    view.update_in(vcx, |v, window, cx| {
        v.on_out(SessionOut::Event(AgentEvent::Approve { request, reply }), window, cx)
    });
}

/// The window as the app builds it: the shell under gpui-component's `Root`, the keymap's keys bound, the app's
/// global handlers listening. Returns the shell and what the global handler saw.
type Seen = Rc<std::cell::RefCell<Vec<(&'static str, &'static str)>>>;

fn app_window(cx: &mut TestAppContext) -> (Entity<Shell>, Seen, &mut VisualTestContext) {
    init_components(cx);
    cx.update(|cx| {
        crate::keys::install(cx, &mu_base::config::MuKeys::default());
    });
    let seen: Seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let (quits, opens, closes) = (seen.clone(), seen.clone(), seen.clone());
    cx.update(|cx| {
        crate::app::on_window_actions(
            cx,
            move |_| quits.borrow_mut().push(("window", "quit-or-close")),
            move |_| opens.borrow_mut().push(("window", "settings")),
            move |name, _| {
                if name == "close_tile" {
                    closes.borrow_mut().push(("window", "quit-or-close"));
                }
            },
        );
    });
    let made = Rc::new(std::cell::RefCell::new(None));
    let slot = made.clone();
    let (_root, vcx) = cx.add_window_view(move |window, cx| {
        let opts = options();
        let shell = cx.new(|cx| shell_without_host(opts, window, cx));
        *slot.borrow_mut() = Some(shell.clone());
        gpui_component::Root::new(shell, window, cx)
    });
    let shell = made.borrow().clone().expect("the shell");
    (shell, seen, vcx)
}

#[gpui::test]
fn the_apps_keys_reach_its_handlers_through_the_root_with_the_composer_focused(cx: &mut TestAppContext) {
    let (shell, seen, vcx) = app_window(cx);
    let key = session_tab(&shell, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    shell.update_in(vcx, |s, window, cx| s.focus_default(window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let view = session_of(&shell, vcx, key);
    let composer = vcx.update(|window, cx| view.read(cx).composer_focused(window, cx));
    assert!(composer, "the composer has the focus at the start");
    vcx.simulate_keystrokes("cmd-q");
    assert_eq!(*seen.borrow(), [("window", "quit-or-close")], "Cmd+Q reaches the app");
    seen.borrow_mut().clear();
    vcx.simulate_keystrokes("cmd-w");
    assert_eq!(*seen.borrow(), [("window", "quit-or-close")], "Cmd+W on the last tile reaches the app");
    seen.borrow_mut().clear();
    vcx.simulate_keystrokes("cmd-,");
    assert_eq!(*seen.borrow(), [("window", "settings")], "Cmd+, reaches the app");
}

/// The keys the dock takes are bound actions too: one that no listener lets through never reaches the dock.
#[gpui::test]
fn tab_opens_a_questions_note_through_the_real_key_bindings(cx: &mut TestAppContext) {
    use mu_base::events::{AskOption, AskQuestion};
    let (shell, _seen, vcx) = app_window(cx);
    let key = session_tab(&shell, vcx);
    let view = session_of(&shell, vcx, key);
    let (reply, _answer) = oneshot::channel();
    let option = |l: &str| AskOption { label: l.into(), description: None, preview: None, kind: None, artifact: None };
    let questions = vec![AskQuestion {
        question: "Which?".into(),
        context: None,
        header: None,
        options: vec![option("alpha"), option("beta")],
        multi: false,
        recommended: None,
        confirm: false,
        skippable: false,
    }];
    view.update_in(vcx, |v, window, cx| v.on_out(SessionOut::Event(AgentEvent::Ask { questions, reply }), window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!view.read_with(vcx, |v, _| v.dock_is_typing()));
    vcx.simulate_keystrokes("tab");
    assert!(view.read_with(vcx, |v, _| v.dock_is_typing()), "Tab opens the note");
    vcx.simulate_keystrokes("escape shift-tab");
    assert!(view.read_with(vcx, |v, _| !v.dock_is_typing()), "Esc closes it again; Shift+Tab is not swallowed");
}

/// The agent list's fields take Esc and Backspace through the real bindings: `jobs_input` and `jobs_confirm` are
/// bound contexts, so `/` does not trap the keys.
#[gpui::test]
fn the_agent_lists_find_field_takes_backspace_and_escape(cx: &mut TestAppContext) {
    use crate::views::agents::Mode as Find;
    let (shell, _seen, vcx) = app_window(cx);
    session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.show_agent_list(window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    // a list with no agents draws nothing, not even its field
    let row = crate::views::agents::Row {
        key: "a".into(),
        title: "an agent".into(),
        host: "here".into(),
        attached: "—".into(),
        ran: "1m".into(),
        cost: String::new(),
        state: crate::views::AgentState::Idle,
        project: "/p".into(),
        started: 0,
        began: 0,
        waiting_since: None,
        archived: false,
        dormant: false,
        pending: false,
        fresh: false,
        pr: None,
    };
    shell.update_in(vcx, |s, _, cx| {
        let list = s.views.iter().find(|h| h.kind == ViewKind::Agents).expect("the agent list").view.clone();
        list.update(cx, |v, cx| v.set_listing(crate::views::agents::Listing::of(vec![row]), cx));
    });
    let mode = |shell: &Entity<Shell>, vcx: &mut VisualTestContext| {
        shell.read_with(vcx, |s, cx| {
            let list = s.views.iter().find(|h| h.kind == ViewKind::Agents).expect("the agent list");
            list.view.read(cx).agents_state().mode.clone()
        })
    };
    shell.update_in(vcx, |s, window, cx| {
        let focus = s.views.iter().find(|h| h.kind == ViewKind::Agents).map(|h| h.view.read(cx).focus.clone());
        window.focus(&focus.expect("the list's focus"), cx);
    });
    vcx.simulate_keystrokes("/");
    assert_eq!(mode(&shell, vcx), Find::Find(String::new()), "/ opens Find and is not part of the filter");
    // the field is in the next frame's dispatch tree
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let list = shell.read_with(vcx, |s, _| s.views.iter().find(|h| h.kind == ViewKind::Agents).unwrap().view.clone());
    let lf = vcx.update(|w, cx| list.read(cx).line_focused(w, cx));
    assert_eq!(lf, Some(true), "the field has the focus");
    vcx.simulate_input("zz");
    let held = vcx.update(|_, cx| list.read(cx).line.as_ref().map(|l| l.read(cx).text(cx)));
    assert_eq!(held.as_deref(), Some("zz"), "the engine holds the text");
    assert_eq!(mode(&shell, vcx), Find::Find("zz".into()));
    vcx.simulate_keystrokes("backspace");
    assert_eq!(mode(&shell, vcx), Find::Find("z".into()), "Backspace deletes");
    vcx.simulate_input("y xy");
    vcx.simulate_keystrokes("alt-backspace");
    assert_eq!(mode(&shell, vcx), Find::Find("zy ".into()), "word backspace deletes a word");
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input("q");
    assert_eq!(mode(&shell, vcx), Find::Find("q".into()), "Select All selects it all, and typing replaces it");
    vcx.simulate_keystrokes("escape");
    assert_eq!(mode(&shell, vcx), Find::Plain, "Esc leaves Find, and the filter is gone");
}

/// Moving the focus from a tile to the left bar takes the keys and the focus ring away from the tile: the list has
/// them, and the tile's composer neither has the keyboard nor draws as focused.
#[gpui::test]
fn focusing_the_left_bar_leaves_the_tile_unfocused(cx: &mut TestAppContext) {
    for keys in ["alt-cmd-left", "ctrl-shift-h", "ctrl-x left"] {
        let (shell, _seen, vcx) = app_window(cx);
        let key = session_tab(&shell, vcx);
        shell.update_in(vcx, |s, window, cx| s.show_agent_list(window, cx));
        shell.update_in(vcx, |s, window, cx| s.focus_view(Focus::Tile(0), window, cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let view = session_of(&shell, vcx, key);
        assert!(vcx.update(|w, cx| view.read(cx).composer_focused(w, cx)), "{keys}: the composer starts with the keys");

        vcx.simulate_keystrokes(keys);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Bar(Side::Left), "{keys}");
        let list =
            shell.read_with(vcx, |s, _| s.views.iter().find(|h| h.kind == ViewKind::Agents).unwrap().view.clone());
        let list_focused = vcx.update(|w, cx| list.read(cx).focus.contains_focused(w, cx));
        assert!(list_focused, "{keys}: the list has the keys");
        assert!(!vcx.update(|w, cx| view.read(cx).composer_focused(w, cx)), "{keys}: the composer gave them up");
        assert!(!view.read_with(vcx, |v, _| v.tile_focused()), "{keys}: the tile does not draw as focused");
        vcx.simulate_input("zz");
        assert_eq!(view.read_with(vcx, |v, cx| v.composer_text(cx)), "", "{keys}: typing does not reach the tile");
    }
}

/// A click into a tile's composer while the bar has the focus moves the focus to that tile: the bar stops drawing
/// as focused and the keys go to the composer.
#[gpui::test]
fn clicking_a_tiles_composer_takes_the_focus_from_the_bar(cx: &mut TestAppContext) {
    let (shell, _seen, vcx) = app_window(cx);
    let key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.show_agent_list(window, cx));
    shell.update_in(vcx, |s, window, cx| s.focus_view(Focus::Bar(Side::Left), window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let field = vcx.debug_bounds("composer-field").expect("the composer's field");
    vcx.simulate_click(field.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));
    let view = session_of(&shell, vcx, key);
    assert!(view.read_with(vcx, |v, _| v.tile_focused()));
    assert!(vcx.update(|w, cx| view.read(cx).composer_focused(w, cx)));
}

/// Ctrl+V pastes the clipboard's text into the composer; an image on the clipboard is not text, and one that is not
/// a picture is said so in the transcript.
#[gpui::test]
fn ctrl_v_pastes_text_and_a_bad_image_says_so(cx: &mut TestAppContext) {
    let (shell, _seen, vcx) = app_window(cx);
    let key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.focus_default(window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let view = session_of(&shell, vcx, key);
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted words".into())));
    vcx.simulate_keystrokes("ctrl-v");
    let text = view.read_with(vcx, |v, cx| v.composer_text(cx));
    assert_eq!(text, "pasted words");
    let png = gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![0x89, b'P', b'N', b'G']);
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image(png)] }));
    vcx.simulate_keystrokes("ctrl-v");
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| {
        assert_eq!(v.composer_text(cx), "pasted words", "an image is not text");
        let said = v
            .agent()
            .entries()
            .iter()
            .any(|e| matches!(&e.block, mu_front::block::Block::Error { text } if text.starts_with("Image: ")));
        assert!(said, "the transcript says the bytes are not a picture");
    });
}

#[gpui::test]
fn closing_the_last_tile_closes_the_tab_then_the_window(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    session_tab(&shell, vcx);
    let seen = Rc::new(std::cell::RefCell::new(0));
    let sink = seen.clone();
    vcx.update(|_, cx| {
        cx.on_action(move |run: &Run, _: &mut App| {
            if run.name == "close_tile" {
                *sink.borrow_mut() += 1;
            }
        });
    });
    let tabs = |shell: &Entity<Shell>, vcx: &mut VisualTestContext| shell.read_with(vcx, |s, _| s.tabs.len());
    let before = tabs(&shell, vcx);
    act(vcx, "window", "close_tile");
    assert_eq!((tabs(&shell, vcx), *seen.borrow()), (before - 1, 0), "a tab goes first");
    while tabs(&shell, vcx) > 1 {
        act(vcx, "window", "close_tile");
    }
    act(vcx, "window", "close_tile");
    assert_eq!((tabs(&shell, vcx), *seen.borrow()), (1, 1), "the last tile asks the app to close the window");
}

#[gpui::test]
fn the_full_palette_filters_on_typing_and_closes(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    act(vcx, "window", "full_palette");
    shell.read_with(vcx, |s, _| assert_eq!(s.palette.as_ref().map(|p| p.model.mode), Some(Mode::Full)));
    vcx.simulate_keystrokes("v i e w");
    shell.read_with(vcx, |s, _| {
        let p = s.palette.as_ref().expect("the palette is open");
        assert_eq!(p.model.query, "view");
        assert!(p.model.rows().iter().any(|r| r.label == "View: jobs"), "the views are listed");
    });
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") { "alt-backspace" } else { "ctrl-backspace" });
    shell.read_with(vcx, |s, _| {
        assert_eq!(s.palette.as_ref().unwrap().model.query, "", "word backspace deletes a word")
    });
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted query".into())));
    vcx.simulate_keystrokes("secondary-v");
    shell.read_with(vcx, |s, _| assert_eq!(s.palette.as_ref().unwrap().model.query, "pasted query"));
    act(vcx, "palette", "cancel");
    shell.read_with(vcx, |s, _| assert!(s.palette.is_none(), "cancel closes the palette"));
}

#[gpui::test]
fn a_view_chosen_in_the_palette_takes_the_focused_tile(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    act(vcx, "window", "open_view");
    shell.read_with(vcx, |s, _| assert_eq!(s.palette.as_ref().map(|p| p.model.mode), Some(Mode::Narrow(Kind::Views))));
    vcx.simulate_keystrokes("j o b s");
    act(vcx, "palette", "run");
    shell.read_with(vcx, |s, _| {
        assert!(s.palette.is_none(), "choosing a view closes the palette");
        assert_eq!(
            s.tab().kind(0),
            Some(&ViewKind::Jobs { session: key }),
            "the jobs view replaces the tile's session"
        );
        assert!(s.views.iter().any(|h| h.kind == ViewKind::Jobs { session: key }), "the view has its entity");
    });
}

#[gpui::test]
fn clicking_a_palette_row_runs_its_outcome_and_closes_the_palette(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    act(vcx, "window", "open_view");
    shell.read_with(vcx, |s, _| assert_eq!(s.palette.as_ref().map(|p| p.model.mode), Some(Mode::Narrow(Kind::Views))));
    // Row 2 in the views picker is Jobs ("Session", "Agent list", "Jobs", …).
    shell.update_in(vcx, |s, window, cx| s.palette_pick(2, window, cx));
    shell.read_with(vcx, |s, _| {
        assert!(s.palette.is_none(), "clicking a row closes the palette");
        assert_eq!(s.tab().kind(0), Some(&ViewKind::Jobs { session: key }));
    });
}

#[gpui::test]
fn next_request_opens_the_oldest_request_then_the_next(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let a = session_tab(&shell, vcx);
    let b = session_tab(&shell, vcx);
    request(&shell, vcx, a, "git push a");
    request(&shell, vcx, b, "git push b");
    // The shell times each request as it comes; here b's came first.
    shell.update_in(vcx, |s, _, _| {
        let now = Instant::now();
        s.waiting.insert(b, now - Duration::from_secs(60));
        s.waiting.insert(a, now);
    });
    act(vcx, "window", "next_request");
    shell.read_with(vcx, |s, _| assert_eq!(s.float, Some(b), "the oldest request opens in the panel"));
    act(vcx, "window", "next_request");
    shell.read_with(vcx, |s, _| assert_eq!(s.float, Some(a), "pressed again, the next request"));
}

#[gpui::test]
fn a_notice_marks_a_hidden_session_unread_and_focusing_it_reads_it(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    // The test shell posts nowhere: the OS is not reached from a test.
    shell.update(vcx, |s, _| s.notifier = Notifier::quiet());
    let a = session_tab(&shell, vcx);
    let b = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.on_notify(b, NotifyKind::TurnEnd, "4m 12s", window, cx));
    shell.read_with(vcx, |s, cx| assert_eq!(s.badge(b, cx), Badge::None, "a shown session is not unread"));
    shell.update_in(vcx, |s, window, cx| s.on_notify(a, NotifyKind::TurnEnd, "4m 12s", window, cx));
    shell.read_with(vcx, |s, cx| assert_eq!(s.badge(a, cx), Badge::Unread, "a hidden session is"));
    // A click on its notification brings its tab forward and reads it.
    shell.update_in(vcx, |s, window, cx| s.focus_session(a, window, cx));
    shell.read_with(vcx, |s, cx| {
        assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(a)));
        assert_eq!(s.badge(a, cx), Badge::None);
    });
}

#[gpui::test]
fn a_pr_notification_click_opens_that_pr_in_the_owning_sessions_panel(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let owner = session_tab(&shell, vcx);
    let other = session_tab(&shell, vcx);
    let repo = mu_github::Repo { host: "github.com".into(), owner: "acme".into(), name: "mu".into() };
    shell.update_in(vcx, |s, window, cx| {
        s.use_prs(mu_front::github::PrService::fixed(), window, cx);
        s.opened.insert(owner, "pr-owner".into());
        assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(other)));
        let click = notify::Click::Pr {
            row: "pr-owner".into(),
            pr: (repo.clone(), 215),
            profile_generation: s.profile_generation,
        };
        s.notification_clicked(click, window, cx);
        assert_eq!(s.tab().last_session, Some(owner));
        assert_eq!(s.tab().focused_view(), Some(&ViewKind::Pr { session: owner }));
    });
    let panel = shell
        .read_with(vcx, |s, cx| {
            s.views.iter().find(|h| h.kind == ViewKind::Pr { session: owner }).and_then(|h| h.view.read(cx).pr_panel())
        })
        .expect("the PR panel");
    panel.read_with(vcx, |p, _| assert_eq!(p.pinned(), Some(&(repo, 215)), "a stacked PR's notice opens that PR"));
}

#[gpui::test]
fn a_session_list_opens_in_the_palette_and_its_pick_goes_to_that_session(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    let view = session_of(&shell, vcx, key);
    let items = vec![Item::Pick {
        kind: Kind::Plans,
        tag: crate::palette::Tag::Plain,
        label: "Attach reconnect".into(),
        detail: "p1".into(),
        value: "p1".into(),
    }];
    view.update(vcx, |_, cx| cx.emit(SessionEvent::Picker { kind: Kind::Plans, items }));
    shell.read_with(vcx, |s, _| {
        let p = s.palette.as_ref().expect("the list opened");
        assert_eq!(p.model.mode, Mode::Narrow(Kind::Plans));
        assert_eq!(p.target, Some(key));
    });
    act(vcx, "palette", "run");
    shell.read_with(vcx, |s, _| assert!(s.palette.is_none()));
    // The session is not connected, so the pick is refused in its transcript (no command is sent).
    view.read_with(vcx, |v, _| {
        let said = v
            .agent()
            .entries()
            .iter()
            .any(|e| matches!(&e.block, mu_front::block::Block::Error { text } if text.contains("Not connected")));
        assert!(said, "the pick reached the session");
    });
}

#[gpui::test]
fn a_layout_snapshot_builds_the_same_tiles_again(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let a = session_tab(&shell, vcx);
    let b = session_tab(&shell, vcx);
    for (key, id) in [(a, "agent-a"), (b, "agent-b")] {
        session_of(&shell, vcx, key).update(vcx, |v, _| v.set_agent_id(id.into()));
    }
    // One tab holds both tiles: b joins a's tab beside it.
    shell.update_in(vcx, |s, window, cx| {
        s.tabs.pop();
        s.active = 0;
        s.tab_mut().split(Some(Axis::Row), ViewKind::Session(b));
        s.after_change(window, cx);
    });
    let node = shell.read_with(vcx, |s, cx| s.layout_snapshot(cx)).expect("a layout");
    let keys = [("agent-a", a), ("agent-b", b)];
    let mut attach = |id: &str| keys.iter().find(|(name, _)| *name == id).map(|(_, k)| *k).expect("an attached agent");
    let (root, tiles, _) = crate::layouts::build(&node, &mut attach).expect("the layout builds");
    assert_eq!(root.leaves().len(), 2);
    assert_eq!(tiles.values().cloned().collect::<Vec<_>>(), vec![ViewKind::Session(a), ViewKind::Session(b)]);
}

#[gpui::test]
fn opening_a_listed_agent_focuses_the_tile_that_shows_it_in_whichever_tab(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let a = session_tab(&shell, vcx);
    session_of(&shell, vcx, a).update(vcx, |v, _| v.set_agent_id("agent-a".into()));
    let b = session_tab(&shell, vcx);
    session_of(&shell, vcx, b).update(vcx, |v, _| v.bind(crate::binding::Target::remote("far/r1", saved("r1"))));
    assert_eq!(shell.read_with(vcx, |s, cx| s.session_of_row("far/r1", cx)), Some(b));
    assert_eq!(shell.read_with(vcx, |s, cx| s.session_of_row("agent-a", cx)), Some(a));
    let sessions = shell.read_with(vcx, |s, _| s.sessions.len());
    // b's tab is the active one; opening a's agent brings a's tab forward and focuses its tile, and makes no tile.
    shell.update_in(vcx, |s, window, cx| s.open_agent("agent-a", None, window, cx));
    shell.read_with(vcx, |s, _| {
        assert_eq!(s.sessions.len(), sessions, "no session is made for a row already shown");
        let tab = &s.tabs[s.active];
        assert_eq!(tab.focused_view(), Some(&ViewKind::Session(a)));
        assert_eq!(s.tabs.iter().filter(|t| t.views().any(|v| *v == ViewKind::Session(a))).count(), 1);
    });
}

fn list_row(key: &str, project: &str, recent: bool) -> crate::views::agents::Row {
    crate::views::agents::Row {
        key: key.into(),
        title: format!("title {key}"),
        host: "here".into(),
        attached: "—".into(),
        ran: "1m".into(),
        cost: String::new(),
        state: crate::views::AgentState::Idle,
        project: project.into(),
        started: 0,
        began: 0,
        waiting_since: None,
        archived: recent,
        dormant: recent,
        pending: false,
        fresh: false,
        pr: None,
    }
}

/// `[gui] agent_list`: every row, the live ones, the active tab's, or the focused session's project's.
#[gpui::test]
fn the_agent_lists_scope_keeps_the_rows_it_names(cx: &mut TestAppContext) {
    use mu_base::config::AgentScope;
    let (shell, vcx) = setup(cx);
    let a = session_tab(&shell, vcx);
    session_of(&shell, vcx, a).update(vcx, |v, _| v.set_agent_id("agent-a".into()));
    let b = session_tab(&shell, vcx);
    session_of(&shell, vcx, b).update(vcx, |v, _| v.set_agent_id("agent-b".into()));
    let home = "/home/me";
    let here =
        shell.read_with(vcx, |s, cx| crate::watch::project(&s.sessions[&b].read(cx).cwd().display().to_string(), home));
    let rows = || {
        vec![list_row("agent-a", "/elsewhere", false), list_row("agent-b", &here, false), list_row("old", &here, true)]
    };
    let keys = |shell: &Entity<Shell>, vcx: &mut VisualTestContext, scope| {
        shell.update(vcx, |s, cx| {
            s.opts.gui.agent_list = scope;
            s.in_scope(rows(), home, cx).into_iter().map(|r| r.key).collect::<Vec<_>>()
        })
    };
    assert_eq!(keys(&shell, vcx, AgentScope::All), ["agent-a", "agent-b", "old"]);
    assert_eq!(keys(&shell, vcx, AgentScope::Live), ["agent-a", "agent-b"], "no ended sessions");
    assert_eq!(keys(&shell, vcx, AgentScope::Tab), ["agent-b"], "b's tab is the active one");
    assert_eq!(keys(&shell, vcx, AgentScope::Project), ["agent-b", "old"], "b's project");
}

/// A click on a project's heading folds it and another unfolds it; "Show more" opens and closes the same way; and
/// the list's limit is `[gui] project_rows`.
#[gpui::test]
fn a_heading_click_folds_its_project_and_the_shape_reaches_the_list(cx: &mut TestAppContext) {
    use crate::views::agents::Head;
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        s.opts.gui.project_rows = 2;
        s.agents_action(AgentOutcome::Head(Head::Fold("/p".into())), window, cx);
        s.agents_action(AgentOutcome::Head(Head::More("/q".into())), window, cx);
        let shape = s.listing(cx).shape;
        assert!(shape.folded.contains("/p") && shape.more.contains("/q"));
        assert_eq!(shape.project_rows, 2);
        assert_eq!(shape.group, mu_base::config::AgentGroup::State, "the list defaults to state sections");
        s.opts.gui.agent_group = mu_base::config::AgentGroup::Project;
        assert_eq!(s.listing(cx).shape.group, mu_base::config::AgentGroup::Project);
        s.agents_action(AgentOutcome::Head(Head::Fold("/p".into())), window, cx);
        assert!(!s.agent_shape.folded.contains("/p"), "a second click unfolds it");
    });
}

/// `agent_N` opens the Nth row the list draws: a folded project's rows are not counted.
#[gpui::test]
fn an_agent_number_key_opens_the_nth_row_the_list_draws(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let a = session_tab(&shell, vcx);
    session_of(&shell, vcx, a).update(vcx, |v, _| v.set_agent_id("agent-a".into()));
    let b = session_tab(&shell, vcx);
    session_of(&shell, vcx, b).update(vcx, |v, _| v.set_agent_id("agent-b".into()));
    shell.update_in(vcx, |s, window, cx| s.show_agent_list(window, cx));
    let set = |shell: &Entity<Shell>, vcx: &mut VisualTestContext, folded: &[&str]| {
        shell.update(vcx, |s, cx| {
            let newest_first = |key, project, started| {
                let mut r = list_row(key, project, false);
                r.started = started;
                r
            };
            let mut l = Listing::of(vec![
                newest_first("hidden", "/a", 3),
                newest_first("agent-a", "/b", 2),
                newest_first("agent-b", "/c", 1),
            ]);
            l.shape.group = mu_base::config::AgentGroup::Project;
            l.shape.folded = folded.iter().map(|p| p.to_string()).collect();
            let list = s.views.iter().find(|h| h.kind == ViewKind::Agents).expect("the agent list").view.clone();
            list.update(cx, |v, cx| v.set_listing(l, cx));
        })
    };
    let focused = |shell: &Entity<Shell>, vcx: &mut VisualTestContext| {
        shell.read_with(vcx, |s, _| s.tabs[s.active].focused_view().cloned())
    };
    set(&shell, vcx, &[]);
    assert!(shell.update_in(vcx, |s, window, cx| s.window_action("agent_2", window, cx)));
    assert_eq!(focused(&shell, vcx), Some(ViewKind::Session(a)), "row 2 of hidden, agent-a, agent-b");
    set(&shell, vcx, &["/a"]);
    shell.update_in(vcx, |s, window, cx| s.window_action("agent_2", window, cx));
    assert_eq!(focused(&shell, vcx), Some(ViewKind::Session(b)), "with /a folded, row 2 is agent-b");
    set(&shell, vcx, &["/a"]);
    let numbers = shell.update(vcx, |s, cx| {
        s.number_hints(true, cx);
        let list = s.views.iter().find(|h| h.kind == ViewKind::Agents).unwrap().view.clone();
        list.read(cx).jump_rows(mu_base::config::JumpCount::Shown)
    });
    assert_eq!(numbers, ["agent-a", "agent-b"], "what the numbers are drawn beside");
}

#[test]
fn a_remote_rows_attach_line_runs_with_its_helper_and_its_state_key() {
    let row = serde_json::from_str::<SourceRow>(
        r#"{"id":"r1","host":"far","attach":["x","r 1"],"helper":"h --flag","state_key":"/k/id"}"#,
    )
    .unwrap()
    .row("far")
    .0;
    let home = mu_common::paths::Home::from_env();
    let link = remote_link(&home, &row).unwrap();
    assert_eq!(link.command, "MU_ATTACH_HELPER='h --flag' 'x' 'r 1'");
    assert_eq!(link.state_key, PathBuf::from("/k/id"));
    let bare = serde_json::from_str::<SourceRow>(r#"{"id":"r2","host":"far"}"#).unwrap().row("far").0;
    let why = remote_link(&home, &bare).err().expect("a row with no attach command has no link");
    assert!(why.contains("no way to open it"), "{why}");
}

fn saved(id: &str) -> SavedSession {
    SavedSession {
        file: format!("remote/far/{id}.jsonl").into(),
        cwd: "/w".into(),
        attach: Some(SavedAttach { command: "true".into(), helper: None, state_key: None, host: Some("far".into()) }),
    }
}

fn remote_row(mark: &std::path::Path, busy: bool) -> serde_json::Value {
    serde_json::json!({
        "id": "r1", "host": "far", "attach": ["true"], "clients": [], "running": busy,
        "stop": ["/bin/sh", "-c", format!("touch '{}'", mark.display())],
    })
}

/// Focuses a tile for a listed remote agent whose stop command touches `mark`.
fn remote_tile(shell: &Entity<Shell>, vcx: &mut VisualTestContext, mark: &std::path::Path, busy: bool) -> SessionKey {
    let (row, actions) = serde_json::from_value::<SourceRow>(remote_row(mark, busy)).unwrap().row("far");
    shell.update(vcx, |s, _| {
        s.roster.remote = vec![row];
        s.roster.actions.insert(("far".into(), "r1".into()), actions);
    });
    show_remote_tile(shell, vcx)
}

fn show_remote_tile(shell: &Entity<Shell>, vcx: &mut VisualTestContext) -> SessionKey {
    session_tab(shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        let k = s.new_session(window, cx);
        s.sessions[&k].update(cx, |v, _| v.bind(crate::binding::Target::remote("far/r1", saved("r1"))));
        s.tab_mut().split(Some(Axis::Row), ViewKind::Session(k));
        s.after_change(window, cx);
        k
    })
}

#[gpui::test]
fn a_remote_row_without_a_stop_action_keeps_its_tile(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let dir = mu_testutil::tmp();
    let key = remote_tile(&shell, vcx, &dir.path().join("stopped"), false);
    shell.update_in(vcx, |s, window, cx| {
        s.roster.actions.clear();
        s.window_action("stop_agent", window, cx);
        assert!(s.note.as_ref().unwrap().to_string().contains("no stop"));
    });
    vcx.run_until_parked();
    assert!(shell.read_with(vcx, |s, _| s.sessions.contains_key(&key)));
}

#[gpui::test]
fn a_remotes_sessions_are_read_again_after_a_failure_and_a_remote_archive_shows(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use mu_base::lifecycle::{
        ArchiveToken, Group, ListArgs, ListPage, Observation, Quiet, Revision, RowState, SESSION_LIST, Scope,
        SessionId, SessionRow,
    };
    let (shell, vcx) = setup(cx);
    // A window always has a tab; a poll draws into it. The default list holds only what that tab's tiles show.
    session_tab(&shell, vcx);
    shell.update(vcx, |s, _| s.opts.gui.agent_list = mu_base::config::AgentScope::All);
    let (conn, mut calls) = HostConn::answered();
    let hub = shell.update(vcx, |s, _| {
        s.hosts.insert("far".into(), conn);
        s.hub.clone()
    });
    let (row, _) =
        serde_json::from_value::<SourceRow>(serde_json::json!({"id": "r1", "host": "far"})).unwrap().row("far");
    let host_commands = [("far".to_string(), "true".to_string())].into();
    let remote = Remote { rows: vec![row], host_commands, ..Remote::default() };
    hub.update(vcx, |h, cx| h.polled((Ok(Vec::new()), remote, None), cx));
    vcx.run_until_parked();

    let mut answer = |vcx: &mut VisualTestContext, scope: Scope, reply: Result<ListPage, String>| {
        let Ok(SessionIn::HostCall { name, args, reply: to }) = calls.try_recv() else { panic!("no call") };
        assert_eq!(name, SESSION_LIST);
        assert_eq!(mu_front::host::decode::<ListArgs>(Ok(args)).unwrap().scope, scope);
        let _ = to.send(reply.map(|page| mu_front::host::encode(&page)));
        vcx.run_until_parked();
    };
    answer(vcx, Scope::Active, Err("the connection was lost".into()));

    hub.update(vcx, |_, cx| cx.emit(crate::hub::HubEvent::Tick));
    vcx.run_until_parked();
    answer(vcx, Scope::Active, Ok(ListPage::default()));
    let filed = SessionRow {
        id: SessionId("r1".into()),
        path: "/far/r1.jsonl".into(),
        title: "Filed over there".into(),
        cwd: "/w".into(),
        modified: 0,
        group: Group::Archived,
        observation: Observation::Current {
            row: RowState::Archived { holder: Quiet::Dormant, archive: ArchiveToken(Revision(1)) },
        },
    };
    answer(vcx, Scope::Archived, Ok(ListPage { rows: vec![filed], next_cursor: None }));
    let archived = shell.update(vcx, |s, cx| s.listing(cx).rows.iter().any(|r| r.key == "far/r1" && r.archived));
    assert!(archived, "the list shows what the host says");
}

#[gpui::test]
fn a_listing_older_than_a_read_tile_does_not_attach_it(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    let hub = shell.read_with(vcx, |s, _| s.hub.clone());
    let agent = serde_json::from_value(serde_json::json!({
        "id": "abc", "cwd": "/w", "started": 0, "clients": [], "running": false, "waiting": false, "locked": false,
    }))
    .unwrap();
    hub.update(vcx, |h, cx| h.polled((Ok(vec![agent]), Remote::default(), None), cx));
    vcx.run_until_parked();
    // Asked while the agent ran; the tile starts reading the session after it stopped.
    let asked = std::time::Instant::now();
    shell.update_in(vcx, |s, window, cx| {
        let row = mu_base::lifecycle::SessionRow {
            id: "abc".into(),
            path: "/s/abc.jsonl".into(),
            title: String::new(),
            cwd: "/w".into(),
            modified: 0,
            group: mu_base::lifecycle::Group::Idle,
            observation: mu_base::lifecycle::Observation::Unavailable {
                reason: mu_base::lifecycle::Refusal::Unavailable,
            },
        };
        s.read_in(key, &row, window, cx);
    });
    vcx.run_until_parked();

    hub.update(vcx, |_, cx| cx.emit(crate::hub::HubEvent::Polled { local: Some(asked), remote: None }));
    vcx.run_until_parked();
    let view = session_of(&shell, vcx, key);
    view.read_with(vcx, |v, _| {
        assert!(v.read_session().is_some() && v.agent_id().is_none(), "the session is still only read");
    });
}

fn close_tile(shell: &Entity<Shell>, vcx: &mut VisualTestContext) {
    shell.update_in(vcx, |s, window, cx| {
        s.window_action("close_tile", window, cx);
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn closing_the_last_tile_on_an_idle_agent_asks_whether_to_stop_it(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let dir = mu_testutil::tmp();
    let mark = dir.path().join("stopped");
    remote_tile(&shell, vcx, &mark, false);
    close_tile(&shell, vcx);
    assert!(vcx.has_pending_prompt(), "the default asks");
    vcx.simulate_prompt_answer("Keep Running");
    vcx.run_until_parked();
    assert!(!mark.exists(), "Keep Running leaves the agent running");

    remote_tile(&shell, vcx, &mark, false);
    close_tile(&shell, vcx);
    vcx.simulate_prompt_answer("Stop Agent");
    vcx.run_until_parked();
    assert!(mark.exists(), "Stop Agent stops it");
}

#[gpui::test]
fn confirming_a_close_keeps_an_agent_a_new_poll_marks_busy(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let dir = mu_testutil::tmp();
    let mark = dir.path().join("stopped");
    for (running, waiting) in [(true, false), (false, true)] {
        remote_tile(&shell, vcx, &mark, false);
        close_tile(&shell, vcx);
        assert!(vcx.has_pending_prompt(), "the agent was idle at close");

        let (hub, remote) = shell.read_with(vcx, |s, _| {
            let mut rows = s.roster.remote.clone();
            rows[0].live.running = running;
            rows[0].live.waiting = waiting;
            let remote = Remote { rows, actions: s.roster.actions.clone(), ..Remote::default() };
            (s.hub.clone(), remote)
        });
        hub.update(vcx, |h, cx| h.polled((Ok(Vec::new()), remote, None), cx));
        vcx.run_until_parked();
        vcx.simulate_prompt_answer("Stop Agent");
        vcx.run_until_parked();
        assert!(!mark.exists(), "confirmation must keep a busy agent (running={running}, waiting={waiting})");
    }
}

#[gpui::test]
fn closing_a_tab_stops_its_idle_agent_but_keeps_its_busy_agent(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let dir = mu_testutil::tmp();
    let mark = dir.path().join("stopped");
    shell.update(vcx, |s, _| s.opts.gui.close_agent = mu_base::config::CloseAgent::Stop);

    let remaining = session_tab(&shell, vcx);
    for busy in [true, false] {
        remote_tile(&shell, vcx, &mark, busy);
        shell.update_in(vcx, |s, window, cx| {
            s.window_action("close_tab", window, cx);
            assert_eq!(s.tabs.len(), 1, "Close Tab should remove the remote agent's tab");
            assert_eq!(s.focused_session(), Some(remaining), "the other tab remains open");
        });
        vcx.run_until_parked();
        assert!(!vcx.has_pending_prompt(), "Stop does not ask");
        assert_eq!(mark.exists(), !busy, "Close Tab should only stop idle agents");
    }
}

#[gpui::test]
fn close_agent_keep_and_stop_do_as_they_say_without_asking(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let dir = mu_testutil::tmp();
    let mark = dir.path().join("stopped");
    shell.update(vcx, |s, _| s.opts.gui.close_agent = mu_base::config::CloseAgent::Keep);
    remote_tile(&shell, vcx, &mark, false);
    close_tile(&shell, vcx);
    assert!(!vcx.has_pending_prompt() && !mark.exists(), "keep: nothing asked, nothing stopped");

    shell.update(vcx, |s, _| s.opts.gui.close_agent = mu_base::config::CloseAgent::Stop);
    remote_tile(&shell, vcx, &mark, false);
    close_tile(&shell, vcx);
    assert!(!vcx.has_pending_prompt() && mark.exists(), "stop: stopped without a question");
}

#[gpui::test]
fn closing_a_tile_keeps_an_agent_shown_in_another_window(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let mark = dir.path().join("stopped");
    // Both windows replace their roster from the hub on every poll.
    let sources = serde_json::json!([["/usr/bin/printf", "%s\\n", remote_row(&mark, false).to_string()]]);
    let config = format!("[sessions]\nsources = {sources}\n");
    let _env = crate::e2e::Env::new(&config, std::sync::Arc::new(|_| crate::e2e::text_reply("hello")));
    let mut first = crate::e2e::App::launch(cx);
    let mut second = first.open_window(cx, None);
    for app in [&mut second, &mut first] {
        app.wait_for("the remote agent", |app| app.shell.read_with(&app.vcx, |s, _| !s.roster.remote.is_empty()));
        show_remote_tile(&app.shell, &mut app.vcx);
    }
    first.shell.update(&mut first.vcx, |s, _| s.opts.gui.close_agent = mu_base::config::CloseAgent::Stop);
    close_tile(&first.shell, &mut first.vcx);
    assert!(!mark.exists(), "an agent shown in another window must keep running");
    second.shell.update_in(&mut second.vcx, |s, window, cx| s.on_polled(None, None, window, cx));
    second.shell.update(&mut second.vcx, |s, _| s.opts.gui.close_agent = mu_base::config::CloseAgent::Stop);
    close_tile(&second.shell, &mut second.vcx);
    assert!(mark.exists(), "closing the last tile stops the idle agent");
}

#[gpui::test]
fn closing_a_tile_on_a_busy_agent_leaves_it_running_and_asks_nothing(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let dir = mu_testutil::tmp();
    let mark = dir.path().join("stopped");
    shell.update(vcx, |s, _| s.opts.gui.close_agent = mu_base::config::CloseAgent::Stop);
    remote_tile(&shell, vcx, &mark, true);
    close_tile(&shell, vcx);
    assert!(!vcx.has_pending_prompt() && !mark.exists(), "a turn that runs is not stopped by closing its tile");
}

#[gpui::test]
fn a_tile_whose_agent_the_polls_stop_listing_says_it_is_gone(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    session_of(&shell, vcx, key).update(vcx, |v, _| v.set_agent_id("gone-1".into()));
    let poll = |listed: bool, shell: &Entity<Shell>, vcx: &mut VisualTestContext| {
        let hub = shell.read_with(vcx, |s, _| s.hub.clone());
        let local = if listed { Ok(Vec::new()) } else { Err("mu agent list failed".to_string()) };
        hub.update(vcx, |h, cx| h.polled((local, Remote::default(), None), cx));
        vcx.run_until_parked();
        session_of(shell, vcx, key).read_with(vcx, |v, _| v.phase())
    };
    for _ in 0..5 {
        assert_ne!(poll(false, &shell, vcx), crate::binding::Phase::Exited, "a failed list says nothing");
    }
    let mut phase = crate::binding::Phase::Attaching;
    for _ in 0..=crate::binding::MISSES {
        phase = poll(true, &shell, vcx);
    }
    assert_eq!(phase, crate::binding::Phase::Exited, "an agent no answered list shows is gone");
    let note = shell.update_in(vcx, |s, window, cx| {
        s.note = None;
        s.window_action("stop_agent", window, cx);
        s.note.as_ref().map(ToString::to_string)
    });
    assert!(note.is_some_and(|n| n.contains("not running")), "a gone agent is not stopped again");
}

#[test]
fn a_setup_flow_starts_on_the_hosts_session() {
    let (a, b) = (SessionKey(1), SessionKey(2));
    assert_eq!(pick_on_host(&[a, b], Some(b), "h"), Ok(b), "the focused one");
    assert_eq!(pick_on_host(&[a, b], None, "h"), Ok(a), "the first one when none focused");
    assert_eq!(pick_on_host(&[a], Some(b), "h"), Ok(a), "focused on another host falls back to first");
    assert_eq!(pick_on_host(&[], None, "far"), Err("Open a session on far first.".into()));
}

/// Every window action the app offers (the keymap's, the palette's, the menus') has an arm in the shell, or is the
/// app's own (Quit and Settings, `app.rs`).
#[gpui::test]
fn every_window_action_is_carried_out(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    session_tab(&shell, vcx);
    // New Tab and the splits start an agent until a tile is a draft (Phase 2): the journeys cover them.
    let starts_an_agent = ["new_tab", "split", "split_right", "split_down"];
    // The test platform's window cannot be zoomed (it panics).
    let needs_a_real_window = ["zoom_window"];
    for name in crate::keys::WINDOW_ACTIONS.iter().filter(|n| {
        !crate::keys::APP_ACTIONS.contains(n) && !starts_an_agent.contains(n) && !needs_a_real_window.contains(n)
    }) {
        let done = shell.update_in(vcx, |s, window, cx| s.window_action(name, window, cx));
        assert!(done, "window.{name} is offered but the shell has no arm for it");
    }
    let bad = shell.update_in(vcx, |s, window, cx| s.window_action("no_such_action", window, cx));
    assert!(!bad);
    for b in mu_front::keymap::all().filter(|b| b.ctx == "window") {
        assert!(crate::keys::handled(b.ctx, b.name), "window.{} is bound in the keymap but not handled", b.name);
    }
}

#[gpui::test]
fn settings_written_to_the_config_apply_to_the_window_now(cx: &mut TestAppContext) {
    let (shell, _seen, vcx) = app_window(cx);
    session_tab(&shell, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    shell.update_in(vcx, |s, window, cx| s.focus_default(window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    let mut cfg = mu_base::config::Configs::default();
    let other = crate::theme::palette_names().into_iter().find(|n| *n != Theme::build(0).name).expect("two themes");
    cfg.mu.theme.source = other.to_string();
    cfg.mu.theme.source_explicit = true;
    let mut table = std::collections::BTreeMap::new();
    table.insert("rename_tab".to_string(), mu_base::config::KeySpec::One("ctrl+shift+y".into()));
    cfg.mu.keys.0.insert("window".into(), table);
    shell.update_in(vcx, |s, window, cx| s.apply_config(&cfg, window, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    assert_eq!(shell.read_with(vcx, |s, _| s.theme.name), other, "the theme applies without a restart");
    let renaming =
        |shell: &Entity<Shell>, vcx: &mut VisualTestContext| shell.read_with(vcx, |s, _| s.tabs[s.active].renaming);
    vcx.simulate_keystrokes("ctrl-shift-y");
    assert!(renaming(&shell, vcx), "the new key renames the tab");
    shell.update_in(vcx, |s, _, _| s.tabs[s.active].renaming = false);
    vcx.simulate_keystrokes("ctrl-x t r");
    assert!(!renaming(&shell, vcx), "the keys it replaced do nothing");
}

#[gpui::test]
fn the_zoom_keys_scale_the_window_and_stop_at_the_bounds(cx: &mut TestAppContext) {
    let (shell, _seen, vcx) = app_window(cx);
    session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.apply_config(&mu_base::config::Configs::default(), window, cx));
    vcx.run_until_parked();
    // The rem a frame is laid out with: the app's `Root` sets it as it draws.
    let rem = |vcx: &mut VisualTestContext| {
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            f32::from(window.rem_size())
        })
    };
    assert_eq!(rem(vcx), 16.0, "100% draws a point as a pixel");

    vcx.simulate_keystrokes("ctrl-shift-=");
    vcx.run_until_parked();
    assert!((rem(vcx) - 17.6).abs() < 1e-3, "zoom in is 110%: {}", rem(vcx));
    act(vcx, "window", "zoom_out");
    act(vcx, "window", "zoom_out");
    assert!((rem(vcx) - 14.4).abs() < 1e-3, "two steps out is 90%: {}", rem(vcx));

    for _ in 0..40 {
        act(vcx, "window", "zoom_in");
    }
    assert_eq!(rem(vcx), 16.0 * f32::from(crate::zoom::MAX) / 100.0, "zoom stops at its largest");
    assert_eq!(shell.read_with(vcx, |s, _| s.opts.gui.zoom), crate::zoom::MAX);

    act(vcx, "window", "zoom_reset");
    assert_eq!(rem(vcx), 16.0, "actual size is 100% again");

    let mut cfg = mu_base::config::Configs::default();
    cfg.mu.gui.zoom = 150;
    shell.update_in(vcx, |s, window, cx| s.apply_config(&cfg, window, cx));
    vcx.run_until_parked();
    assert_eq!(rem(vcx), 24.0, "a zoom written in Settings applies at once");
}

#[gpui::test]
fn apply_config_updates_display_settings_without_clobbering_in_session_theme(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let mut cfg = mu_base::config::Configs::default();
    cfg.mu.display.hide_thinking_block = Some(false);
    cfg.mu.display.fold = Some(mu_base::config::DisplayFold::Expanded);
    cfg.mu.display.smooth_streaming = Some(false);
    shell.update_in(vcx, |s, window, cx| s.apply_config(&cfg, window, cx));
    shell.read_with(vcx, |s, _| {
        assert!(s.opts.show_thinking);
        assert!(!s.opts.smooth);
        assert_eq!(s.opts.fold, mu_front::block::Fold::Expanded);
    });
}

#[gpui::test]
fn left_bar_keys_fire_once_even_after_config_reinstalls(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    let cfg = mu_base::config::Configs::default();
    let mut custom = mu_base::config::Configs::default();
    custom
        .mu
        .keys
        .0
        .entry("window".into())
        .or_default()
        .insert("rename_tab".into(), mu_base::config::KeySpec::One("ctrl+shift+y".into()));
    shell.update_in(vcx, |s, window, cx| {
        crate::keys::install(cx, &cfg.mu.keys);
        // Change an unrelated binding and restore it so both reloads rebind the map.
        s.apply_config(&custom, window, cx);
        s.apply_config(&cfg, window, cx);
    });
    // Leave room for a duplicate `j` to overshoot the next draft.
    shell.update_in(vcx, |s, window, cx| {
        let settings = s.opts.draft.clone();
        for text in ["first draft", "second draft", "third draft"] {
            let k = s.new_session(window, cx);
            s.sessions[&k].update(cx, |v, cx| {
                v.make_draft(settings.clone(), None, window, cx);
                v.draft(text, window, cx);
            });
            s.parked_drafts.insert(k);
        }
        s.show_agent_list(window, cx);
        s.window_action("focus_left_bar", window, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    // A single `S` on a parked draft shows exactly one confirmation alert.
    vcx.simulate_keystrokes("shift-s");
    assert!(vcx.has_pending_prompt(), "discarding a parked draft asks once");
    vcx.simulate_prompt_answer("Cancel");
    assert!(!vcx.has_pending_prompt(), "a single S press must not open multiple alerts");

    // A single `j` moves the selection by one row, not once per rebind.
    let list = shell.read_with(vcx, |s, _| s.agent_list()).expect("the agent list");
    assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 0);
    vcx.simulate_keystrokes("j");
    assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 1);
}

#[gpui::test]
fn clicking_text_inside_an_unfocused_tile_focuses_it(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let k0 = session_tab(&shell, vcx);
    // Put a text block in Tile(0) so markdown renders selectable text, then split so Tile(1) has focus.
    shell.update_in(vcx, |s, window, cx| {
        s.sessions[&k0].update(cx, |v, cx| {
            v.on_out(
                crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::Text("click this text to focus".into())),
                window,
                cx,
            );
            v.on_out(
                crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::TurnEnd { aborted: false }),
                window,
                cx,
            );
        });
        s.window_action("split_right", window, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_ne!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));

    let at = vcx.debug_bounds("block-reply").expect("reply block in tile 0").center();
    vcx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));
}

#[gpui::test]
fn dragging_across_the_live_terminal_copies_the_visible_prompt(cx: &mut TestAppContext) {
    let (shell, _, vcx) = app_window(cx);
    let key = session_tab(&shell, vcx);
    let (input, _keys) = tokio::sync::mpsc::unbounded_channel();
    let (reply, _size) = tokio::sync::oneshot::channel();
    use mu_base::events::AgentEvent;
    shell.update_in(vcx, |s, window, cx| {
        s.sessions[&key].update(cx, |v, cx| {
            for event in [
                AgentEvent::ToolStart {
                    id: "p1".into(),
                    name: "bash".into(),
                    builtin: true,
                    args: serde_json::json!({"command":"login", "pty":true}),
                },
                AgentEvent::PtyOpen { id: "p1".into(), input, reply },
            ] {
                v.on_out(crate::bridge::SessionOut::Event(event), window, cx);
            }
        });
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    let url = shell.update_in(vcx, |s, window, cx| {
        s.sessions[&key].update(cx, |v, cx| {
            let width = v.agent().pty.as_ref().unwrap().size().0 as usize;
            let url = format!("https://example.org/login?code={}", "x".repeat(width));
            v.on_out(
                crate::bridge::SessionOut::Event(AgentEvent::ToolOutput {
                    id: "p1".into(),
                    chunk: format!("old\rOpen:\r\n{url}\r\nCode: "),
                }),
                window,
                cx,
            );
            url
        })
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let card = vcx.debug_bounds("pty-card").expect("interactive terminal");
    let bottom = card.bottom() - gpui::px(11.0);
    let start = gpui::point(
        card.left() + gpui::px(crate::theme::metrics::PAD + 1.0),
        bottom - gpui::px(3.5 * crate::theme::ty::CODE.line),
    );
    let end = gpui::point(card.center().x, bottom - gpui::px(0.5 * crate::theme::ty::CODE.line));
    let none = gpui::Modifiers::none();
    vcx.simulate_mouse_down(start, gpui::MouseButton::Left, none);
    vcx.simulate_mouse_move(end, gpui::MouseButton::Left, none);
    vcx.simulate_mouse_up(end, gpui::MouseButton::Left, none);
    vcx.simulate_keystrokes("cmd-c");
    let clip = vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(clip, Some(format!("Open:\n{url}\nCode: ")));

    shell.update_in(vcx, |s, window, cx| {
        s.sessions[&key].update(cx, |v, cx| {
            v.on_out(
                crate::bridge::SessionOut::Event(AgentEvent::ToolOutput { id: "p1".into(), chunk: "\rNext: ".into() }),
                window,
                cx,
            );
        });
    });
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("untouched".into()));
    });
    vcx.simulate_keystrokes("cmd-c");
    let clip = vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(clip.as_deref(), Some("untouched"), "a repaint invalidates the old selection");
}

#[gpui::test]
fn clicking_a_pty_tile_or_its_composer_forwards_keys_to_the_terminal(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let k0 = session_tab(&shell, vcx);
    let (input, mut keys) = tokio::sync::mpsc::unbounded_channel();
    let (reply, _size) = tokio::sync::oneshot::channel();
    shell.update_in(vcx, |s, window, cx| {
        s.sessions[&k0].update(cx, |v, cx| {
            v.on_out(
                crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::ToolStart {
                    id: "p1".into(),
                    name: "bash".into(),
                    args: serde_json::json!({"command": "read -p 'ok? '", "pty": true}),
                    builtin: true,
                }),
                window,
                cx,
            );
            v.on_out(
                crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::PtyOpen {
                    id: "p1".into(),
                    input,
                    reply,
                }),
                window,
                cx,
            );
        });
        s.window_action("split_right", window, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_ne!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));

    // Clicking the PTY card in the unfocused tile focuses it and forwards keys to the PTY.
    let card = vcx.debug_bounds("pty-card").expect("pty card in tile 0").center();
    vcx.simulate_mouse_down(card, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(card, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.run_until_parked();
    let next_bytes = |keys: &mut tokio::sync::mpsc::UnboundedReceiver<mu_base::events::PtyInput>| {
        while let Ok(ev) = keys.try_recv() {
            if let mu_base::events::PtyInput::Bytes(b) = ev {
                return Some(b);
            }
        }
        None
    };

    assert_eq!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));
    vcx.simulate_keystrokes("a");
    assert_eq!(next_bytes(&mut keys), Some(b"a".to_vec()), "key after clicking pty-card did not reach PTY");
    vcx.simulate_keystrokes("f10");
    assert_eq!(next_bytes(&mut keys), Some(b"\x1b[21~".to_vec()), "F10 belongs to the terminal");

    // Clicking Tile 0's composer (left tile x, composer y) still keeps keys routed to the PTY.
    let field_y = vcx.debug_bounds("composer-field").expect("composer field").center().y;
    let tile0_composer = gpui::point(card.x, field_y);
    vcx.simulate_mouse_down(tile0_composer, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(tile0_composer, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_keystrokes("b");
    assert_eq!(next_bytes(&mut keys), Some(b"b".to_vec()), "key after clicking composer did not reach PTY");

    // Switch focus back to Tile 1, then click directly into Tile 0's composer.
    let tile1_composer = vcx.debug_bounds("composer-field").expect("tile 1 composer").center();
    vcx.simulate_mouse_down(tile1_composer, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(tile1_composer, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_ne!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));

    vcx.simulate_mouse_down(tile0_composer, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(tile0_composer, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Tile(0));
    vcx.simulate_keystrokes("c");
    assert_eq!(
        next_bytes(&mut keys),
        Some(b"c".to_vec()),
        "key after switching from another tile via composer did not reach PTY"
    );
}

#[gpui::test]
fn exited_tile_new_agent_replaces_it_in_place_with_a_fresh_draft(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let old_key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        s.sessions[&old_key].update(cx, |v, cx| {
            v.on_out(crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::Exit), window, cx);
        });
        s.after_change(window, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    // Pressing Return activates the primary "New Agent" button on ConnState::Exited.
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    shell.read_with(vcx, |s, cx| {
        assert_eq!(s.tab().tiles.len(), 1, "replaces the tile in place");
        let new_key = s.tab().focused_view().and_then(ViewKind::session).expect("a session in tile 0");
        assert_ne!(new_key, old_key, "the exited session was replaced by a new draft");
        assert!(s.sessions[&new_key].read(cx).is_draft(), "the replacement tile is a fresh draft");
        assert!(!s.sessions.contains_key(&old_key), "the old exited session is pruned");
    });
}

#[gpui::test]
fn exited_restartable_tile_new_agent_button_still_replaces_with_a_fresh_draft(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let old_key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        s.sessions[&old_key].update(cx, |v, cx| {
            v.set_agent_id("local-1".into());
            v.on_out(crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::Exit), window, cx);
        });
        s.after_change(window, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    // With a resumable agent, leading buttons are Close Tile (0) and New Agent (1), primary is Restart.
    let at = vcx.debug_bounds("dock-button-1").expect("New Agent button in dock").center();
    vcx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    shell.read_with(vcx, |s, cx| {
        let new_key = s.tab().focused_view().and_then(ViewKind::session).expect("a session in tile 0");
        assert_ne!(new_key, old_key);
        assert!(s.sessions[&new_key].read(cx).is_draft(), "New Agent button replaces the exited tile with a draft");
    });
}

#[gpui::test]
fn exited_tile_tab_switches_active_button_to_close_tile(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let _first = session_tab(&shell, vcx);
    let exited_key = shell.update_in(vcx, |s, window, cx| {
        s.window_action("split_right", window, cx);
        let k = s.tab().focused_view().and_then(ViewKind::session).expect("second tile");
        s.sessions[&k].update(cx, |v, cx| {
            v.on_out(crate::bridge::SessionOut::Event(mu_base::events::AgentEvent::Exit), window, cx);
        });
        s.after_change(window, cx);
        k
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(shell.read_with(vcx, |s, _| s.tab().tiles.len()), 2);

    // Tab moves focus from "New Agent" to "Close Tile"; Shift+Tab moves it back; Left moves it to "Close Tile".
    vcx.simulate_keystrokes("tab");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes("shift-tab");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes("left");
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    // Pressing Return now activates "Close Tile" instead of "New Agent".
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    shell.read_with(vcx, |s, _| {
        assert_eq!(s.tab().tiles.len(), 1, "Tab + Return closed the exited tile");
        assert!(!s.sessions.contains_key(&exited_key), "the closed exited session is pruned");
    });
}

#[gpui::test]
fn folder_picker_shortcut_opens_and_navigates_with_keyboard(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    vcx.update(|_, cx| {
        crate::keys::install(cx, &mu_base::config::MuKeys::default());
    });
    let dir_a = std::path::PathBuf::from("/tmp/proj-a");
    let dir_b = std::path::PathBuf::from("/tmp/proj-b");
    let key = shell.update_in(vcx, |s, window, cx| {
        let k = s.new_draft_tab(window, cx);
        let places =
            crate::places::Places::stamped(Vec::new(), vec![(20, dir_a.clone()), (10, dir_b.clone())], Vec::new());
        s.sessions[&k].update(cx, |v, cx| {
            v.set_places(places, cx);
            v.set_draft_host(crate::places::DraftHost::Local, Some(dir_a.clone()), cx);
        });
        s.after_change(window, cx);
        k
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    let view = shell.read_with(vcx, |s, _| s.sessions[&key].clone());
    assert!(vcx.read_entity(&view, |v, _| v.place_rows().is_empty()));

    vcx.simulate_keystrokes("cmd-o");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!vcx.read_entity(&view, |v, _| v.place_rows().is_empty()), "Cmd+O opens the folder picker");

    vcx.simulate_keystrokes("down");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.read_entity(&view, |v, _| v.place_rows().is_empty()), "Enter picks and closes the popup");
    assert_eq!(
        vcx.read_entity(&view, |v, _| v.draft_place()),
        Some((crate::places::DraftHost::Local, dir_b)),
        "Down + Enter selected the second folder"
    );
}

#[gpui::test]
fn host_picker_shortcut_opens_and_navigates_with_keyboard(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    vcx.update(|_, cx| {
        crate::keys::install(cx, &mu_base::config::MuKeys::default());
    });
    let dir = std::path::PathBuf::from("/tmp/proj-a");
    let key = shell.update_in(vcx, |s, window, cx| {
        let k = s.new_draft_tab(window, cx);
        let places = crate::places::Places::stamped(vec!["dev-vm".into()], vec![(20, dir.clone())], Vec::new());
        s.sessions[&k].update(cx, |v, cx| {
            v.set_places(places, cx);
            v.set_draft_host(crate::places::DraftHost::Local, Some(dir.clone()), cx);
        });
        s.after_change(window, cx);
        k
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    let view = shell.read_with(vcx, |s, _| s.sessions[&key].clone());
    assert!(vcx.read_entity(&view, |v, _| v.place_rows().is_empty()));

    vcx.simulate_keystrokes("cmd-shift-o");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!vcx.read_entity(&view, |v, _| v.place_rows().is_empty()), "Cmd+Shift+O opens the host picker");

    vcx.simulate_keystrokes("down");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.read_entity(&view, |v, _| v.place_rows().is_empty()), "Enter picks and closes the popup");
    assert_eq!(
        vcx.read_entity(&view, |v, _| v.draft_place().map(|(host, _)| host)),
        Some(crate::places::DraftHost::Remote("dev-vm".into())),
        "Down + Enter selected the remote"
    );
}

#[gpui::test]
fn switching_from_a_draft_tile_parks_it_and_preserves_its_composer_text(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    // Create a tab with a draft session and type unsent text in its composer.
    let draft_key = shell.update_in(vcx, |s, window, cx| {
        let k = s.new_session(window, cx);
        let settings = s.opts.draft.clone();
        s.sessions[&k].update(cx, |v, cx| {
            v.make_draft(settings, None, window, cx);
            v.draft("work in progress", window, cx);
        });
        s.tabs.push(Tab::new(ViewKind::Session(k)));
        s.active = s.tabs.len() - 1;
        s.after_change(window, cx);
        k
    });
    // Create another session in a second tab and switch the first tab's tile to it via put_in_tile.
    let other_key = shell.update_in(vcx, |s, window, cx| {
        let other = s.new_session(window, cx);
        s.sessions[&other].update(cx, |v, _| v.set_agent_id("agent-other".into()));
        s.put_in_tile(ViewKind::Session(other), cx);
        s.after_change(window, cx);
        other
    });
    // The draft was parked, kept in sessions, and listed in the sidebar with its composer text as title.
    let draft_row = format!("{}{}", crate::watch::DRAFT_KEY, draft_key.0);
    shell.read_with(vcx, |s, cx| {
        assert!(s.sessions.contains_key(&draft_key), "displaced draft must not be dropped");
        assert!(s.parked_drafts.contains(&draft_key));
        assert_eq!(s.sessions[&draft_key].read(cx).composer_text(cx), "work in progress");
        assert_eq!(s.tabs[s.active].focused_view(), Some(&ViewKind::Session(other_key)));
        let rows = s.listing(cx).rows;
        let found = rows.iter().find(|r| r.key == draft_row).expect("draft appears in sidebar");
        assert_eq!(found.title, "work in progress");
    });
    // Opening the draft row from the sidebar restores the exact draft session and its composer text.
    shell.update_in(vcx, |s, window, cx| s.open_agent(&draft_row, None, window, cx));
    shell.read_with(vcx, |s, cx| {
        assert_eq!(s.tabs[s.active].focused_view(), Some(&ViewKind::Session(draft_key)));
        assert_eq!(s.sessions[&draft_key].read(cx).composer_text(cx), "work in progress");
    });
}

#[gpui::test]
fn switching_from_an_empty_draft_tile_does_not_park_it(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    // An empty draft tile (as opened by a new window or tab) replaced by another session must not become a parked draft.
    let empty_draft = shell.update_in(vcx, |s, window, cx| {
        let k = s.new_session(window, cx);
        let settings = s.opts.draft.clone();
        s.sessions[&k].update(cx, |v, cx| v.make_draft(settings, None, window, cx));
        s.tabs.push(Tab::new(ViewKind::Session(k)));
        s.active = s.tabs.len() - 1;
        s.after_change(window, cx);
        k
    });
    shell.update_in(vcx, |s, window, cx| {
        let other = s.new_session(window, cx);
        s.sessions[&other].update(cx, |v, _| v.set_agent_id("agent-other".into()));
        s.put_in_tile(ViewKind::Session(other), cx);
        s.after_change(window, cx);
    });
    let draft_row = format!("{}{}", crate::watch::DRAFT_KEY, empty_draft.0);
    shell.read_with(vcx, |s, cx| {
        assert!(!s.parked_drafts.contains(&empty_draft), "empty draft must not be parked");
        assert!(!s.sessions.contains_key(&empty_draft), "empty displaced draft must be released");
        assert!(s.listing(cx).rows.iter().all(|r| r.key != draft_row), "empty draft must not appear in sidebar");
    });

    // A whitespace-only draft is also treated as empty.
    let ws_draft = shell.update_in(vcx, |s, window, cx| {
        let k = s.new_session(window, cx);
        let settings = s.opts.draft.clone();
        s.sessions[&k].update(cx, |v, cx| {
            v.make_draft(settings, None, window, cx);
            v.draft("   \n\t ", window, cx);
        });
        s.put_in_tile(ViewKind::Session(k), cx);
        s.after_change(window, cx);
        k
    });
    shell.update_in(vcx, |s, window, cx| {
        let other = s.new_session(window, cx);
        s.sessions[&other].update(cx, |v, _| v.set_agent_id("agent-other-2".into()));
        s.put_in_tile(ViewKind::Session(other), cx);
        s.after_change(window, cx);
    });
    shell.read_with(vcx, |s, _| {
        assert!(!s.parked_drafts.contains(&ws_draft), "whitespace-only draft must not be parked");
        assert!(!s.sessions.contains_key(&ws_draft), "whitespace-only draft must be released");
    });

    // Reopening a parked draft, clearing its composer, and switching away drops it instead of leaving it parked.
    let cleared_draft = shell.update_in(vcx, |s, window, cx| {
        let k = s.new_session(window, cx);
        let settings = s.opts.draft.clone();
        s.sessions[&k].update(cx, |v, cx| {
            v.make_draft(settings, None, window, cx);
            v.draft("temporary note", window, cx);
        });
        s.put_in_tile(ViewKind::Session(k), cx);
        s.after_change(window, cx);
        let other = s.new_session(window, cx);
        s.sessions[&other].update(cx, |v, _| v.set_agent_id("agent-other-3".into()));
        s.put_in_tile(ViewKind::Session(other), cx);
        s.after_change(window, cx);
        k
    });
    let cleared_row = format!("{}{}", crate::watch::DRAFT_KEY, cleared_draft.0);
    shell.read_with(vcx, |s, _| assert!(s.parked_drafts.contains(&cleared_draft)));
    shell.update_in(vcx, |s, window, cx| {
        s.open_agent(&cleared_row, None, window, cx);
        s.sessions[&cleared_draft].update(cx, |v, cx| v.draft("", window, cx));
        let other = s.new_session(window, cx);
        s.sessions[&other].update(cx, |v, _| v.set_agent_id("agent-other-4".into()));
        s.put_in_tile(ViewKind::Session(other), cx);
        s.after_change(window, cx);
    });
    shell.read_with(vcx, |s, cx| {
        assert!(!s.parked_drafts.contains(&cleared_draft), "cleared draft must not stay parked");
        assert!(!s.sessions.contains_key(&cleared_draft), "cleared draft must be released");
        assert!(s.listing(cx).rows.iter().all(|r| r.key != cleared_row), "cleared draft must not appear in sidebar");
    });
}

#[gpui::test]
fn switching_from_a_live_session_preserves_unsent_text_and_a_paste(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let a = session_tab(&shell, vcx);
    session_of(&shell, vcx, a).update(vcx, |v, _| v.set_agent_id("agent-a".into()));
    let view = session_of(&shell, vcx, a);
    view.update_in(vcx, |v, window, cx| v.draft("half-typed prompt ", window, cx));
    shell.update_in(vcx, |s, w, cx| s.focus_default(w, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let paste = "a pasted line\n".repeat(20);
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(paste.clone())));
    vcx.simulate_keystrokes("ctrl-v");
    let label = view.read_with(vcx, |v, cx| v.composer_text(cx));
    assert!(label.starts_with("half-typed prompt [Paste #"));
    let expanded = format!("half-typed prompt {paste}");
    // Replacing the tile with another session detaches `a` and saves its unsent composer text.
    shell.update_in(vcx, |s, window, cx| {
        let b = s.new_session(window, cx);
        s.sessions[&b].update(cx, |v, _| v.set_agent_id("agent-b".into()));
        s.put_in_tile(ViewKind::Session(b), cx);
        s.after_change(window, cx);
    });
    shell.read_with(vcx, |s, _| {
        assert!(!s.sessions.contains_key(&a), "live session detached when no tile shows it");
        assert_eq!(s.composer_drafts.get("agent-a").map(|draft| draft.text.as_str()), Some(expanded.as_str()));
    });
    // Restoring it on a newly attached session puts the text back in its composer.
    shell.update_in(vcx, |s, window, cx| {
        let reopened = s.new_session(window, cx);
        s.restore_composer_draft(reopened, "agent-a", window, cx);
        let reopened = s.sessions[&reopened].read(cx);
        assert_eq!(reopened.composer_text(cx), label);
        let draft = reopened.composer_draft(cx);
        assert_eq!(draft.text, expanded);
        assert_eq!(draft.pasted.len(), 1);
        assert_eq!(&draft.text[draft.pasted[0].clone()], paste);
        assert!(!s.composer_drafts.contains_key("agent-a"));
    });
}

#[gpui::test]
fn focus_left_bar_opens_and_focuses_the_sidebar_and_bars_do_not_dim(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    assert!(!shell.read_with(vcx, |s, _| s.tabs[s.active].left_on));
    shell.update_in(vcx, |s, window, cx| s.window_action("focus_left_bar", window, cx));
    shell.read_with(vcx, |s, _| {
        assert!(s.tabs[s.active].left_on, "focus_left_bar opens the left bar if hidden");
        assert_eq!(s.tabs[s.active].focus, Focus::Bar(Side::Left));
    });
    // Focusing back to the tile must not dim the sidebar.
    shell.update_in(vcx, |s, window, cx| s.window_action("focus_right", window, cx));
    shell.read_with(vcx, |s, cx| {
        assert!(matches!(s.tabs[s.active].focus, Focus::Tile(_)));
        let list = s.agent_list().expect("agent list view");
        assert!(!list.read(cx).is_dimmed(), "sidebars are never dimmed");
    });
}

#[gpui::test]
fn focus_right_bar_opens_and_focuses_the_sidebar(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        assert!(!s.tab().right_on);
        assert!(s.window_action("focus_right_bar", window, cx));
        assert!(s.tab().right_on);
        assert_eq!(s.tab().focus, Focus::Bar(Side::Right));
        assert!(matches!(s.tab().focused_view(), Some(ViewKind::Jobs { session }) if *session == key));

        s.window_action("focus_right_bar", window, cx);
        assert!(s.note.as_ref().is_some_and(|n| n.as_str().contains("already")));
        assert_eq!(s.tab().focus, Focus::Bar(Side::Right));

        s.window_action("toggle_right_bar", window, cx);
        assert!(!s.tab().right_on);
        assert!(matches!(s.tab().focus, Focus::Tile(_)));
    });
}

#[gpui::test]
fn sidebar_filter_and_grouping_controls_update_the_listing(cx: &mut TestAppContext) {
    use crate::views::agents::Head;
    use mu_base::config::{AgentGroup, AgentScope};
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        assert_eq!(s.listing(cx).shape.scope, AgentScope::Tab);
        assert_eq!(s.listing(cx).shape.group, AgentGroup::State);
        s.agents_action(AgentOutcome::Head(Head::Scope(AgentScope::Live)), window, cx);
        assert_eq!(s.listing(cx).shape.scope, AgentScope::Live);
        s.window_action("cycle_agent_scope", window, cx);
        assert_eq!(s.listing(cx).shape.scope, AgentScope::Project);
        s.agents_action(AgentOutcome::CycleGroup, window, cx);
        assert_eq!(s.listing(cx).shape.group, AgentGroup::Project);
        s.window_action("cycle_agent_group", window, cx);
        assert_eq!(s.listing(cx).shape.group, AgentGroup::None);
        s.agents_action(AgentOutcome::Head(Head::CycleGroup), window, cx);
        assert_eq!(s.listing(cx).shape.group, AgentGroup::State);
    });
}

/// What the active tab shows as focused: a tile, or a shown bar section whose list has a row to select.
fn visibly_focused(s: &Shell, cx: &App) -> bool {
    let tab = s.tab();
    match tab.focus {
        Focus::Tile(i) => tab.tiles.contains_key(&i),
        Focus::Bar(side) => {
            let (bar, on) = match side {
                Side::Left => (tab.left.as_ref(), tab.left_on),
                Side::Right => (tab.right.as_ref(), tab.right_on),
            };
            let Some(bar) = bar.filter(|_| on) else { return false };
            match bar.views.get(bar.selected) {
                Some(ViewKind::Agents) => !s.listing(cx).shown("").is_empty(),
                Some(_) => true,
                None => false,
            }
        }
    }
}

/// The shell notifies for many reasons (a poll, a tab, a menu) and the window draws its tiles again each time: a
/// tile's transcript is replayed, not built, unless the tile itself changed.
#[gpui::test]
fn a_shell_redraw_does_not_build_a_tiles_transcript_again(cx: &mut TestAppContext) {
    use crate::pane;
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    let tile = session_of(&shell, vcx, key);
    for i in 0..30 {
        tile.update_in(vcx, |v, window, cx| {
            v.on_out(SessionOut::Event(AgentEvent::Notice(format!("note {i}"))), window, cx)
        });
    }
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let built = pane::draws("transcript");
    assert!(built > 0, "the first frame builds it");
    for _ in 0..5 {
        shell.update(vcx, |_, cx| cx.notify());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(pane::draws("transcript"), built, "a redraw of the shell built the transcript again");
}

/// The agent poll comes every 2 s: one that finds the rows it found before leaves the window alone, since a redraw
/// of a long transcript each time is most of an idle window's CPU.
#[gpui::test]
fn a_poll_that_finds_nothing_new_does_not_redraw_the_window(cx: &mut TestAppContext) {
    use mu_base::live::LiveSession;
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    let redraws = Rc::new(std::cell::Cell::new(0));
    let counted = redraws.clone();
    vcx.update(|_, cx| cx.observe(&shell, move |_, _| counted.set(counted.get() + 1)).detach());
    // A remote row: a local one would start a real observer, which the test scheduler rejects.
    let row = |running: bool| LiveRow {
        live: LiveSession {
            path: "remote/far/a.jsonl".into(),
            pid: 0,
            print_run: false,
            inbox: false,
            started: "2026-01-01T00:00:00Z".into(),
            kind: Some("agent".into()),
            agent: None,
            cwd: Some("/w".into()),
            parent: None,
            abort: false,
            waiting: false,
            locked: false,
            client: None,
            clients: Vec::new(),
            running,
        },
        parent: None,
        modified: None,
        title: Some("Deploy".into()),
        host: Some("far".into()),
        hint: None,
        attach: None,
        helper: None,
        state_key: None,
        actions: Vec::new(),
    };
    let mut poll = |running: bool| {
        let hub = shell.update_in(vcx, |s, _, _| {
            s.opts.gui.agent_list = mu_base::config::AgentScope::All;
            s.hub.clone()
        });
        let remote = Remote { rows: vec![row(running)], ..Remote::default() };
        hub.update(vcx, |h, cx| h.polled((Ok(Vec::new()), remote, None), cx));
        vcx.run_until_parked();
        redraws.get()
    };
    assert!(poll(false) > 0, "a new agent is a change");
    let seen = redraws.get();
    assert_eq!(poll(false), seen, "the same rows again change nothing");
    assert!(poll(true) > seen, "an agent that starts running is a change");
}

/// The agent list's card carries the PR of its session while PR features are on (a ready service), and nothing
/// otherwise (no token, or `[github] enabled = false`).
#[gpui::test]
fn a_row_carries_its_sessions_pr_only_while_pr_features_are_on(cx: &mut TestAppContext) {
    use crate::launch::AgentRow;
    use crate::views::pr::tests::summary;
    use mu_base::prlink::{GithubRepo, LinkSource, PrLink};
    use mu_front::github::{PrService, PrState, Repo, SessionPrInput};
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    let link = PrLink {
        host: "github.com".into(),
        owner: "acme".into(),
        name: "mu".into(),
        number: 214,
        url: "https://github.com/acme/mu/pull/214".into(),
        source: LinkSource::Created,
        linked_at: "2026-01-01T00:00:00.000Z".into(),
    };
    let row = AgentRow {
        id: "a".into(),
        modified: None,
        first_prompt: None,
        cwd: "/w/mu".into(),
        started: 1,
        title: Some("one".into()),
        owner: None,
        client: None,
        clients: Vec::new(),
        running: false,
        waiting: false,
        locked: false,
        repo: Some(GithubRepo { host: "github.com".into(), owner: "acme".into(), name: "mu".into() }),
        prs: vec![link.clone()],
    };
    let service = PrService::fixed();
    let input = SessionPrInput {
        repo: Some(Repo::github("acme", "mu")),
        branch: None,
        ahead: None,
        links: vec![link],
        focused: false,
    };
    service.set_prs("a", input, vec![summary(214, "b", "main", PrState::Merged)]);
    shell.update_in(vcx, |s, _, cx| {
        s.opts.gui.agent_list = mu_base::config::AgentScope::All;
        s.roster.local.push(row);
        assert!(s.listing(cx).rows.iter().all(|r| r.pr.is_none()), "no PR features until the service is ready");
    });
    shell.update_in(vcx, |s, window, cx| {
        s.use_prs(service, window, cx);
        let listing = s.listing(cx);
        let mark = listing.rows.iter().find(|r| r.key == "a").and_then(|r| r.pr.clone()).expect("the row's PR");
        assert_eq!((mark.number, mark.state), (214, PrState::Merged));
        assert!(listing.has_prs());
    });
    shell.update_in(vcx, |s, window, cx| {
        s.use_prs(PrService::disabled(), window, cx);
        assert!(s.listing(cx).rows.iter().all(|r| r.pr.is_none()), "a service that is off shows nothing");
    });
}

/// The PR badge of a session opens the PR panel in the right bar and a second press closes it; the panel's column is
/// built when the panel changes and not when the shell redraws.
#[gpui::test]
fn the_pr_badge_toggles_the_panel_in_the_right_bar_and_a_shell_redraw_does_not_build_it_again(cx: &mut TestAppContext) {
    use crate::pane;
    use mu_front::github::PrService;
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.use_prs(PrService::fixed(), window, cx));
    let session = session_of(&shell, vcx, key);
    let open = |shell: &Entity<Shell>, vcx: &mut VisualTestContext| {
        shell.read_with(vcx, |s, _| {
            s.tab().right_on && s.tab().right.as_ref().is_some_and(|b| b.views.contains(&ViewKind::Pr { session: key }))
        })
    };
    assert!(!open(&shell, vcx));
    session.update(vcx, |_, cx| cx.emit(SessionEvent::TogglePr));
    assert!(open(&shell, vcx), "the badge opens the panel beside the tile");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let built = pane::draws("pr-panel");
    assert!(built > 0, "the first frame builds it");
    for _ in 0..5 {
        shell.update(vcx, |_, cx| cx.notify());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(pane::draws("pr-panel"), built, "a redraw of the shell built the panel again");
    session.update(vcx, |_, cx| cx.emit(SessionEvent::TogglePr));
    assert!(!open(&shell, vcx), "a second press closes it");
}

#[gpui::test]
fn pull_requests_filters_opens_owners_or_pins_and_does_not_rebuild_on_shell_redraw(cx: &mut TestAppContext) {
    let (shell, _, vcx) = app_window(cx);
    let owner = session_tab(&shell, vcx);
    let owned = crate::pr_panel::tests_kit::open().summary;
    let pr = mu_base::prlink::parse_pr_url(&owned.url).unwrap();
    let links = vec![pr.link(mu_base::prlink::LinkSource::Tool, String::new())];
    session_of(&shell, vcx, owner).update_in(vcx, |v, window, cx| {
        let status = mu_base::events::StatusSnapshot { pr_links: links, ..Default::default() };
        v.on_out(SessionOut::Event(AgentEvent::Status(status)), window, cx);
    });
    let mut unowned = owned.clone();
    unowned.number += 1;
    unowned.url = format!("https://github.com/acme/mu/pull/{}", unowned.number);
    unowned.head_ref = "not-the-session-branch".into();
    act(vcx, "window", "show_pull_requests");
    let pulls = shell.read_with(vcx, |s, cx| s.pulls_view(cx).unwrap());
    pulls.update(vcx, |p, cx| p.replace([vec![owned.clone()], vec![unowned.clone()]], cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let built = crate::pane::draws("pull-requests");
    assert!(built > 0);
    pulls.update(vcx, |p, cx| p.replace([vec![owned.clone()], vec![unowned.clone()]], cx));
    shell.update(vcx, |_, cx| cx.notify());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(crate::pane::draws("pull-requests"), built);
    assert_eq!(pulls.read_with(vcx, |p, _| p.selected().unwrap().number), owned.number);
    vcx.simulate_keystrokes("tab");
    assert_eq!(pulls.read_with(vcx, |p, _| p.selected().unwrap().number), unowned.number);
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("pr-back").is_some());
    act(vcx, "window", "show_pull_requests");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes("1 enter");
    assert_eq!(shell.read_with(vcx, |s, _| s.tab().focused_view().cloned()), Some(ViewKind::Session(owner)));
}

#[gpui::test]
fn the_files_key_opens_a_review_tile_beside_the_panel_and_escape_closes_it(cx: &mut TestAppContext) {
    let (shell, _, vcx) = app_window(cx);
    let session = session_tab(&shell, vcx);
    let panel = shell.update_in(vcx, |s, window, cx| {
        let service = mu_front::github::PrService::fixed();
        let detail = crate::pr_panel::tests_kit::open();
        service.set_prs("review", mu_front::github::SessionPrInput::default(), vec![detail.summary]);
        s.opened.insert(session, "review".into());
        s.use_prs(service, window, cx);
        let kind = s.show_pr().expect("PR panel");
        s.tab_mut().set_focus(Focus::Bar(Side::Right));
        s.after_change(window, cx);
        s.views.iter().find(|h| h.kind == kind).and_then(|h| h.view.read(cx).pr_panel()).unwrap()
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    panel.update(vcx, |p, cx| p.show(crate::pr_panel::tests_kit::open(), vec![], cx));
    shell.update_in(vcx, |s, window, cx| s.focus_now(window, cx));
    vcx.simulate_keystrokes("f");
    vcx.run_until_parked();
    assert!(panel.read_with(vcx, |p, _| p.note().is_none()), "{:?}", panel.read_with(vcx, |p, _| p.note().cloned()));
    shell.read_with(vcx, |s, cx| {
        let kind = ViewKind::PrDiff { session };
        assert_eq!(s.tab().focused_view(), Some(&kind));
        assert!(s.views.iter().any(|h| h.kind == kind && h.view.read(cx).pr_diff().is_some()));
        assert!(s.tab().right_on);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    shell.update_in(vcx, |s, window, cx| s.focus_now(window, cx));
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    shell.read_with(vcx, |s, _| {
        assert!(!s.tab().tiles.values().any(|v| matches!(v, ViewKind::PrDiff { .. })));
        assert!(s.tab().right_on);
    });
}

#[gpui::test]
fn pr_panel_merge_options_update_the_menu_without_refreshing_the_shell(cx: &mut TestAppContext) {
    use crate::pr_panel::{PrEvent, tests_kit};
    use mu_front::github::PrService;

    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| s.use_prs(PrService::fixed(), window, cx));
    session_of(&shell, vcx, key).update(vcx, |_, cx| cx.emit(SessionEvent::TogglePr));
    let panel = shell
        .read_with(vcx, |s, cx| {
            s.views.iter().find(|h| h.kind == ViewKind::Pr { session: key }).and_then(|h| h.view.read(cx).pr_panel())
        })
        .expect("the PR panel");
    panel.update(vcx, |p, cx| p.show(tests_kit::open(), Vec::new(), cx));

    let redraws = Rc::new(std::cell::Cell::new(0));
    let counted = redraws.clone();
    vcx.update(|_, cx| cx.observe(&shell, move |_, _| counted.set(counted.get() + 1)).detach());
    panel.update(vcx, |_, cx| cx.emit(PrEvent::MergeOptionsChanged));

    let methods = vcx.update(|_, cx| crate::menus::shown(cx).and_then(|marks| marks.methods));
    assert_eq!(methods.expect("the menu shows merge methods").allowed, [true, false, true]);
    assert_eq!(redraws.get(), 0, "updating the menu must not refresh PR sources");
}
/// A prompt from the PR panel goes to an agent: a check or a comment to the session the panel follows, a stack's
/// rebase to the session that owns the stack's lowest open PR, whichever tile it is in; the panel says who got it.
#[gpui::test]
fn the_panels_prompts_reach_the_agents_that_own_the_pr(cx: &mut TestAppContext) {
    use crate::bridge::{Session, SessionIn};
    use crate::pr_panel::PrEvent;
    use mu_base::events::StatusSnapshot;
    use mu_base::prlink::{GithubRepo, LinkSource, PrLink};
    use mu_front::github::{PrService, Repo};
    let (shell, vcx) = setup(cx);
    let (a, b) = shell.update_in(vcx, |s, window, cx| {
        let a = s.new_session(window, cx);
        let b = s.new_session(window, cx);
        let mut tab = Tab::new(ViewKind::Session(a));
        tab.split(None, ViewKind::Session(b));
        s.tabs.push(tab);
        s.active = s.tabs.len() - 1;
        s.after_change(window, cx);
        (a, b)
    });
    let mut inboxes = Vec::new();
    for (key, id, links) in [(a, "agent-a", vec![214u64]), (b, "agent-b", Vec::new())] {
        let (session, rx) = Session::channel();
        let view = session_of(&shell, vcx, key);
        view.update_in(vcx, |v, window, cx| {
            v.attach(session, window, cx);
            v.set_agent_id(id.into());
            let status = StatusSnapshot {
                repo: Some(Box::new(GithubRepo { host: "github.com".into(), owner: "acme".into(), name: "mu".into() })),
                pr_links: links
                    .iter()
                    .map(|n| PrLink {
                        host: "github.com".into(),
                        owner: "acme".into(),
                        name: "mu".into(),
                        number: *n,
                        url: format!("https://github.com/acme/mu/pull/{n}"),
                        source: LinkSource::Tool,
                        linked_at: "2026-01-01T00:00:00.000Z".into(),
                    })
                    .collect(),
                ..Default::default()
            };
            v.on_out(SessionOut::Event(AgentEvent::Status(status)), window, cx);
        });
        inboxes.push(rx);
    }
    shell.update_in(vcx, |s, window, cx| s.use_prs(PrService::fixed(), window, cx));
    // The panel of b.
    session_of(&shell, vcx, b).update(vcx, |_, cx| cx.emit(SessionEvent::TogglePr));
    let panel = shell
        .read_with(vcx, |s, cx| {
            s.views.iter().find(|h| h.kind == ViewKind::Pr { session: b }).and_then(|h| h.view.read(cx).pr_panel())
        })
        .expect("the panel's entity");

    let prompt_of = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<SessionIn>| loop {
        match rx.try_recv() {
            Ok(SessionIn::Command(mu_base::events::Command::Presence(_))) => {}
            Ok(SessionIn::Command(
                mu_base::events::Command::Prompt(input) | mu_base::events::Command::FollowUp(input),
            )) => return Some(input.text),
            _ => return None,
        }
    };
    shell.update_in(vcx, |s, window, cx| {
        s.pr_event(b, PrEvent::Send("fix the check".into()), window, cx);
    });
    assert_eq!(prompt_of(&mut inboxes[1]).as_deref(), Some("fix the check"), "the followed session gets it");
    assert_eq!(prompt_of(&mut inboxes[0]), None);
    let told = panel.read_with(vcx, |p, _| p.note().cloned()).expect("the panel says who got it");
    assert!(told.text.starts_with("Sent to "), "{told:?}");

    shell.update_in(vcx, |s, window, cx| {
        let ev = PrEvent::Rebase {
            prompt: "rebase it".into(),
            repo: Repo::github("acme", "mu"),
            number: 214,
            head: "jh/pr-chips".into(),
        };
        s.pr_event(b, ev, window, cx);
    });
    assert_eq!(
        prompt_of(&mut inboxes[0]).as_deref(),
        Some("rebase it"),
        "the session linked to the PR gets the rebase"
    );
    assert_eq!(prompt_of(&mut inboxes[1]), None);

    shell.update_in(vcx, |s, window, cx| {
        let ev = PrEvent::Rebase {
            prompt: "rebase the other".into(),
            repo: Repo::github("acme", "mu"),
            number: 999,
            head: "nobody".into(),
        };
        s.pr_event(b, ev, window, cx);
    });
    assert_eq!(prompt_of(&mut inboxes[1]).as_deref(), Some("rebase the other"), "no owner: the followed session");
}

fn presence_told(rx: &mut tokio::sync::mpsc::UnboundedReceiver<SessionIn>) -> Vec<bool> {
    let mut told = Vec::new();
    while let Ok(SessionIn::Command(mu_base::events::Command::Presence(on))) = rx.try_recv() {
        told.push(on);
    }
    told
}

#[gpui::test]
fn only_the_focused_tile_tells_its_agent_the_user_is_there(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let (a, b) = shell.update_in(vcx, |s, window, cx| {
        let a = s.new_session(window, cx);
        let b = s.new_session(window, cx);
        let mut tab = Tab::new(ViewKind::Session(a));
        tab.split(None, ViewKind::Session(b));
        s.tabs.push(tab);
        s.active = s.tabs.len() - 1;
        s.after_change(window, cx);
        (a, b)
    });
    let mut inbox = std::collections::HashMap::new();
    for key in [a, b] {
        let (session, rx) = Session::channel();
        session_of(&shell, vcx, key).update_in(vcx, |v, window, cx| v.attach(session, window, cx));
        inbox.insert(key, rx);
    }
    let tile_of = |s: &Shell, key: SessionKey| {
        s.tab().tiles.iter().find(|(_, k)| **k == ViewKind::Session(key)).map(|(id, _)| *id).expect("a tile")
    };
    let focus = |key: SessionKey, vcx: &mut VisualTestContext| {
        shell.update_in(vcx, |s, window, cx| {
            let tile = tile_of(s, key);
            s.focus_view(Focus::Tile(tile), window, cx);
        });
    };
    type Inbox = std::collections::HashMap<SessionKey, tokio::sync::mpsc::UnboundedReceiver<SessionIn>>;
    let drain = |inbox: &mut Inbox, key: SessionKey| presence_told(inbox.get_mut(&key).unwrap());

    focus(b, vcx);
    drain(&mut inbox, a);
    drain(&mut inbox, b);

    focus(a, vcx);
    assert_eq!(drain(&mut inbox, a), [true], "the tile that gets the focus says the user is there");
    assert_eq!(drain(&mut inbox, b), [false], "the tile that loses it says the user left");

    shell.update_in(vcx, |s, window, cx| s.on_window_activation(false, window, cx));
    assert_eq!(drain(&mut inbox, a), [false], "a minimized or deactivated window is not the user's focus");
    assert!(drain(&mut inbox, b).is_empty(), "a tile the user was not at has nothing to retract");

    shell.update_in(vcx, |s, window, cx| s.on_window_activation(true, window, cx));
    assert_eq!(drain(&mut inbox, a), [true]);
    assert!(drain(&mut inbox, b).is_empty());

    shell.update_in(vcx, |s, _, cx| s.pulse_presence(cx));
    assert!(drain(&mut inbox, b).is_empty(), "the tile without the focus never pulses");
}

#[gpui::test]
fn every_focus_action_leaves_one_visible_focus(cx: &mut TestAppContext) {
    use crate::launch::AgentRow;
    let (shell, vcx) = setup(cx);
    session_tab(&shell, vcx);
    shell.update_in(vcx, |s, window, cx| {
        s.opts.gui.agent_list = mu_base::config::AgentScope::All;
        s.roster.local.push(AgentRow {
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            id: "a".into(),
            cwd: "/w/mu".into(),
            started: 1,
            title: Some("one".into()),
            owner: None,
            client: None,
            clients: Vec::new(),
            running: false,
            waiting: false,
            locked: false,
        });
        s.window_action("split_right", window, cx);
        s.window_action("split_down", window, cx);
        let tab = s.tab_mut();
        tab.toggle_bar(Side::Left, ViewKind::Agents);
        tab.toggle_bar(Side::Right, ViewKind::Agents);
    });
    for action in [
        "focus_next",
        "focus_prev",
        "focus_left",
        "focus_right",
        "focus_up",
        "focus_down",
        "focus_left_bar",
        "focus_next",
        "focus_left_bar",
        "focus_prev",
        "focus_right",
        "focus_right",
        "focus_right",
        "focus_left",
        "focus_left",
        "focus_left",
        "focus_left",
    ] {
        shell.update_in(vcx, |s, window, cx| {
            s.window_action(action, window, cx);
            assert!(visibly_focused(s, cx), "{action}: focus {:?} is not visible", s.tab().focus);
        });
    }
}

/// What a window action can change, as one comparable value.
fn window_state(s: &Shell) -> String {
    let tabs: Vec<String> = s
        .tabs
        .iter()
        .map(|t| {
            format!(
                "{:?}",
                (&t.name, t.renaming, &t.root, &t.tiles, t.focus, t.zoom, t.left_on, t.right_on, &t.left, &t.right)
            )
        })
        .collect();
    format!(
        "{tabs:?} {} {:?} {:?} {} {} {:?} {} {:?}",
        s.active,
        s.opts.gui.agent_list,
        s.opts.gui.agent_group,
        s.opts.gui.zoom,
        s.palette.is_some(),
        s.float,
        s.left_bar_width,
        s.right_bar_width
    )
}

/// Every window action, run where it cannot apply, changes the window or says why it did not.
#[gpui::test]
fn a_window_action_that_cannot_apply_changes_something_or_says_why(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    type Make = fn(SessionKey) -> Tab;
    let states: [(&str, Make, bool); 3] = [
        ("one session tile", |k| Tab::new(ViewKind::Session(k)), false),
        (
            "a sidebar focused",
            |k| {
                let mut tab = Tab::new(ViewKind::Session(k));
                tab.toggle_bar(Side::Left, ViewKind::Agents);
                tab.set_focus(Focus::Bar(Side::Left));
                tab
            },
            true,
        ),
        ("only the agent list", |_| Tab::new(ViewKind::Agents), false),
    ];
    // New Tab and the splits start a draft: they apply from any focus (including sidebars), and the journeys run them.
    let applies_always = ["new_tab", "split", "split_right", "split_down"];
    let needs_a_real_window = ["zoom_window"];
    let app_owned = crate::keys::APP_ACTIONS;
    for (state, make, _bar_focused) in states {
        for name in crate::keys::WINDOW_ACTIONS
            .iter()
            .copied()
            .filter(|n| !app_owned.contains(n) && !needs_a_real_window.contains(n) && !applies_always.contains(n))
        {
            shell.update_in(vcx, |s, window, cx| {
                s.tabs = vec![make(key)];
                s.active = 0;
                s.palette = None;
                s.float = None;
                s.note = None;
                let before = window_state(s);
                assert!(s.window_action(name, window, cx), "window.{name} is no action");
                assert!(
                    window_state(s) != before || s.note.is_some(),
                    "window.{name} with {state} changed nothing and said nothing"
                );
            });
        }
    }
}

#[gpui::test]
fn the_refusals_of_the_window_actions_name_their_reason(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    let note_of = |name: &str, shell: &Entity<Shell>, vcx: &mut VisualTestContext| {
        shell.update_in(vcx, |s, window, cx| {
            s.note = None;
            s.window_action(name, window, cx);
            s.note.as_ref().map(ToString::to_string)
        })
    };
    shell.update_in(vcx, |s, _, _| s.tabs = vec![Tab::new(ViewKind::Session(key))]);
    let only_tab = note_of("close_tab", &shell, vcx).expect("close_tab on the only tab says why");
    assert!(only_tab.contains("only tab"), "{only_tab}");
    assert!(note_of("next_tab", &shell, vcx).expect("one tab").contains("only one tab"));
    assert!(note_of("tab_3", &shell, vcx).expect("no such tab").contains("no tab 3"));
    assert!(note_of("focus_next", &shell, vcx).expect("one tile").contains("one tile"));
    assert!(note_of("swap_left", &shell, vcx).expect("no neighbour").contains("No tile left"));
    assert!(note_of("agent_4", &shell, vcx).expect("no row").contains("no agent 4"));
    assert!(note_of("stop_agent", &shell, vcx).expect("no agent").contains("no agent to stop"));
    assert!(note_of("next_request", &shell, vcx).expect("none waiting").contains("No request"));

    shell.update_in(vcx, |s, _, _| {
        let mut tab = Tab::new(ViewKind::Session(key));
        tab.toggle_bar(Side::Left, ViewKind::Agents);
        tab.set_focus(Focus::Bar(Side::Left));
        s.tabs = vec![tab];
    });
    for (name, word) in [("close_tile", "sidebar"), ("zoom", "sidebar"), ("taller", "width")] {
        let note = note_of(name, &shell, vcx).unwrap_or_else(|| panic!("{name} with a sidebar focused says why"));
        assert!(note.contains(word), "{name}: {note}");
        assert!(shell.read_with(vcx, |s, _| s.tabs[0].left_on), "{name} leaves the sidebar shown");
    }
    assert!(note_of("focus_left_bar", &shell, vcx).expect("already focused").contains("already"));
}

#[gpui::test]
fn the_menu_marks_follow_the_sidebars_and_the_rename_item_needs_a_session(cx: &mut TestAppContext) {
    let (shell, vcx) = setup(cx);
    let key = session_tab(&shell, vcx);
    let marks = |_: &Entity<Shell>, vcx: &mut VisualTestContext| {
        vcx.update(|_, cx| crate::menus::shown(cx)).expect("the menu bar is set")
    };
    shell.update_in(vcx, |s, window, cx| s.window_action("toggle_left_bar", window, cx));
    assert!(marks(&shell, vcx).left_bar && !marks(&shell, vcx).right_bar);
    shell.update_in(vcx, |s, window, cx| s.window_action("toggle_left_bar", window, cx));
    assert!(!marks(&shell, vcx).left_bar);
    shell.update_in(vcx, |s, window, cx| {
        s.tabs = vec![Tab::new(ViewKind::Agents)];
        s.active = 0;
        s.menu_slash("/rename ", window, cx);
        assert!(s.note.as_ref().is_some_and(|n| n.as_str().contains("Focus a session")), "{:?}", s.note);
        s.tabs = vec![Tab::new(ViewKind::Session(key))];
        s.note = None;
        s.menu_slash("/rename ", window, cx);
        assert_eq!(s.note, None, "a focused session takes the command");
    });
}

// ---------------------------------------------------------------- opening a session

mod opening {
    use super::super::agents::fits;
    use super::*;
    use mu_base::config::OpenSession;

    fn agent(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>, id: &str) -> SessionKey {
        let k = s.new_session(window, cx);
        s.sessions[&k].update(cx, |v, _| v.set_agent_id(id.into()));
        k
    }

    fn draft(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>, text: &str) -> SessionKey {
        let k = s.new_session(window, cx);
        let settings = s.opts.draft.clone();
        s.sessions[&k].update(cx, |v, cx| {
            v.make_draft(settings, None, window, cx);
            if !text.is_empty() {
                v.draft(text, window, cx);
            }
        });
        k
    }

    /// A shell with one tab of one tile showing `first` (a draft with `text`, or an agent when `None`).
    fn one_tile(
        shell: &Entity<Shell>,
        vcx: &mut VisualTestContext,
        mode: OpenSession,
        first: Option<&str>,
    ) -> SessionKey {
        shell.update_in(vcx, |s, window, cx| {
            s.opts.gui.open_session = mode;
            s.opts.gui.min_tile_width = 100;
            let k = match first {
                Some(text) => draft(s, window, cx, text),
                None => agent(s, window, cx, "first"),
            };
            s.tabs = vec![Tab::new(ViewKind::Session(k))];
            s.active = 0;
            s.after_change(window, cx);
            k
        })
    }

    fn open(shell: &Entity<Shell>, vcx: &mut VisualTestContext, id: &str, how: Option<OpenSession>) -> SessionKey {
        shell.update_in(vcx, |s, window, cx| {
            let k = agent(s, window, cx, id);
            s.open_session(k, how, window, cx);
            s.after_change(window, cx);
            k
        })
    }

    #[test]
    fn fit_needs_room_for_one_more_column_beside_the_open_bars() {
        let left = Some(metrics::LEFT_BAR_W);
        let right = Some(metrics::RIGHT_BAR_W);
        assert!(fits(1500.0, [None, None], 2, 500));
        assert!(!fits(1500.0, [None, None], 3, 500));
        assert!(fits(1500.0, [left, None], 1, 500), "(1500 - 261) / 2");
        assert!(!fits(1500.0, [left, None], 2, 500), "(1500 - 261) / 3");
        assert!(!fits(1500.0, [left, right], 1, 500), "(1500 - 261 - 301) / 2");
        assert!(!fits(1500.0, [Some(500.0), None], 1, 500), "a wider sidebar leaves less room to split");
    }

    #[gpui::test]
    fn fit_adds_equal_columns_then_opens_a_tab_and_leaves_the_tab_alone(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        let first = one_tile(&shell, vcx, OpenSession::Fit, None);
        let b = open(&shell, vcx, "b", None);
        shell.read_with(vcx, |s, _| {
            assert_eq!((s.tabs.len(), s.tab().columns()), (1, 2));
            assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(b)));
        });
        shell.update_in(vcx, |s, _, _| {
            s.opts.gui.min_tile_width = 100_000;
            s.tab_mut().set_focus(Focus::Tile(0));
            s.tab_mut().toggle_zoom();
        });
        let c = open(&shell, vcx, "c", None);
        shell.read_with(vcx, |s, _| {
            assert_eq!((s.tabs.len(), s.active), (2, 1), "too narrow: a new tab comes forward");
            assert_eq!(s.tab().first_session(), Some(c));
            assert_eq!(s.tabs[0].columns(), 2);
            assert_eq!(s.tabs[0].zoom, Some(0), "the tab it left keeps its layout and zoom");
            assert_eq!(s.tabs[0].kind(0), Some(&ViewKind::Session(first)));
        });
    }

    #[gpui::test]
    fn split_replace_and_tab_place_by_mode_and_a_one_off_overrides_it(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        let first = one_tile(&shell, vcx, OpenSession::Split, None);
        open(&shell, vcx, "b", None);
        shell.read_with(vcx, |s, _| assert_eq!((s.tabs.len(), s.tab().tiles.len()), (1, 2), "split"));
        shell.update(vcx, |s, _| s.opts.gui.open_session = OpenSession::Tab);
        open(&shell, vcx, "c", None);
        shell.read_with(vcx, |s, _| assert_eq!((s.tabs.len(), s.active, s.tabs[0].tiles.len()), (2, 1, 2), "tab"));
        shell.update_in(vcx, |s, _, _| s.active = 0);
        let d = open(&shell, vcx, "d", Some(OpenSession::Replace));
        shell.read_with(vcx, |s, _| {
            assert_eq!((s.tabs.len(), s.tab().tiles.len()), (2, 2), "a Shift-click replaces whatever the mode is");
            assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(d)));
        });
        shell.update(vcx, |s, _| s.opts.gui.open_session = OpenSession::Replace);
        open(&shell, vcx, "e", Some(OpenSession::Split));
        shell.read_with(vcx, |s, _| {
            assert_eq!(s.tab().tiles.len(), 3, "an Alt-click splits");
            assert!(s.tab().tiles.values().any(|v| *v == ViewKind::Session(first)));
        });
        open(&shell, vcx, "f", Some(OpenSession::Tab));
        shell.read_with(vcx, |s, _| assert_eq!(s.tabs.len(), 3, "a Cmd-click opens a tab"));
    }

    #[gpui::test]
    fn an_untouched_empty_draft_is_filled_in_place_and_a_draft_with_text_is_kept(cx: &mut TestAppContext) {
        for mode in [OpenSession::Fit, OpenSession::Split, OpenSession::Tab] {
            let (shell, vcx) = setup(cx);
            let blank = one_tile(&shell, vcx, mode, Some(""));
            let a = open(&shell, vcx, "a", None);
            shell.read_with(vcx, |s, _| {
                assert_eq!((s.tabs.len(), s.tab().tiles.len()), (1, 1), "{mode:?}: no blank draft is left beside");
                assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(a)));
                assert!(!s.sessions.contains_key(&blank), "{mode:?}: the empty draft is released");
            });
        }
        for mode in [OpenSession::Fit, OpenSession::Split, OpenSession::Tab] {
            let (shell, vcx) = setup(cx);
            let typed = one_tile(&shell, vcx, mode, Some("work in progress"));
            open(&shell, vcx, "a", None);
            shell.read_with(vcx, |s, cx| {
                assert!(s.tabs.iter().any(|t| t.views().any(|v| *v == ViewKind::Session(typed))), "{mode:?}");
                assert_eq!(s.sessions[&typed].read(cx).composer_text(cx), "work in progress");
            });
        }
        let (shell, vcx) = setup(cx);
        let typed = one_tile(&shell, vcx, OpenSession::Replace, Some("kept text"));
        open(&shell, vcx, "a", None);
        shell.read_with(vcx, |s, _| assert!(s.parked_drafts.contains(&typed), "replace parks a draft with text"));
    }

    #[gpui::test]
    fn a_tab_in_tab_mode_with_two_tiles_does_not_reuse_a_blank_draft(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        one_tile(&shell, vcx, OpenSession::Tab, Some(""));
        shell.update_in(vcx, |s, window, cx| {
            let k = agent(s, window, cx, "x");
            s.tab_mut().split(Some(Axis::Row), ViewKind::Session(k));
            s.tab_mut().set_focus(Focus::Tile(0));
        });
        open(&shell, vcx, "a", None);
        shell.read_with(vcx, |s, _| assert_eq!((s.tabs.len(), s.tabs[0].tiles.len()), (2, 2)));
    }

    #[gpui::test]
    fn a_sidebar_open_goes_by_the_tile_focused_last(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        one_tile(&shell, vcx, OpenSession::Replace, None);
        let b = open(&shell, vcx, "b", Some(OpenSession::Split));
        shell.update_in(vcx, |s, window, cx| {
            s.tab_mut().set_focus(Focus::Tile(0));
            s.tab_mut().toggle_bar(Side::Left, ViewKind::Agents);
            s.tab_mut().set_focus(Focus::Bar(Side::Left));
            let c = agent(s, window, cx, "c");
            s.open_session(c, None, window, cx);
            assert_eq!(s.tab().kind(0), Some(&ViewKind::Session(c)), "tile 0 had the focus last");
            assert_eq!(s.tab().kind(1), Some(&ViewKind::Session(b)));
        });
    }

    #[gpui::test]
    fn replace_keeps_a_follow_focus_view_open_and_replaces_a_pinned_one(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        let first = one_tile(&shell, vcx, OpenSession::Replace, None);
        shell.update_in(vcx, |s, _, _| {
            s.tab_mut().split(Some(Axis::Row), ViewKind::Review { session: first, pinned: false });
        });
        let b = open(&shell, vcx, "b", None);
        shell.read_with(vcx, |s, _| {
            assert_eq!(s.tab().kind(0), Some(&ViewKind::Session(b)), "the session tile is replaced");
            assert_eq!(s.tab().kind(1), Some(&ViewKind::Review { session: b, pinned: false }), "the review follows");
        });
        shell.update_in(vcx, |s, _, _| {
            s.tab_mut().set_focus(Focus::Tile(1));
            s.tab_mut().pin().unwrap();
        });
        let c = open(&shell, vcx, "c", None);
        shell.read_with(vcx, |s, _| {
            assert_eq!(s.tab().kind(1), Some(&ViewKind::Session(c)), "a pinned view is replaced as it is");
            assert_eq!(s.tab().kind(0), Some(&ViewKind::Session(b)));
        });
    }

    #[gpui::test]
    fn an_open_session_is_focused_where_it_is_and_the_zoom_of_a_sibling_ends(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        let first = one_tile(&shell, vcx, OpenSession::Split, None);
        let b = open(&shell, vcx, "b", None);
        shell.update_in(vcx, |s, window, cx| {
            s.tab_mut().toggle_zoom();
            assert_eq!(s.tab().zoom, Some(1));
            s.open_session(first, None, window, cx);
            assert_eq!((s.tab().focused_view(), s.tab().zoom), (Some(&ViewKind::Session(first)), None));
            assert_eq!(s.tab().tiles.len(), 2, "no tile is made for it");
        });
        // another tab: the open brings it forward
        shell.update_in(vcx, |s, window, cx| {
            s.new_tab(window, cx);
            assert_eq!(s.active, 1);
            s.open_session(b, None, window, cx);
            assert_eq!((s.active, s.tab().focused_view()), (0, Some(&ViewKind::Session(b))));
        });
    }

    #[gpui::test]
    fn the_palette_and_the_floating_panel_open_like_the_list(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        one_tile(&shell, vcx, OpenSession::Split, None);
        let b = open(&shell, vcx, "b", None);
        shell.update_in(vcx, |s, window, cx| {
            s.tab_mut().toggle_bar(Side::Left, ViewKind::Agents);
            s.tab_mut().set_focus(Focus::Bar(Side::Left));
            s.show_agent("b".into(), window, cx);
            assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(b)), "an open session is jumped to");
            assert!(s.tab().left.as_ref().is_some_and(|l| l.views == [ViewKind::Agents]), "the sidebar stays");
            let tiles = s.tab().tiles.len();
            let f = agent(s, window, cx, "f");
            s.float = Some(f);
            s.open_float_in_tile(window, cx);
            assert_eq!((s.float, s.tab().tiles.len()), (None, tiles + 1));
            assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(f)));
            assert!(s.tab().left.as_ref().is_some_and(|l| l.views == [ViewKind::Agents]));
        });
    }

    #[gpui::test]
    fn the_left_bar_belongs_to_the_window(cx: &mut TestAppContext) {
        let (shell, vcx) = setup(cx);
        one_tile(&shell, vcx, OpenSession::Tab, None);
        shell.update_in(vcx, |s, window, cx| {
            s.window_action("toggle_left_bar", window, cx);
            s.new_tab(window, cx);
            assert!(s.tab().left_on && s.tab().left.is_some(), "a new tab shows the bar");
            assert!(s.menu_marks(cx).left_bar);
            s.window_action("toggle_left_bar", window, cx);
            s.window_action("tab_1", window, cx);
            assert!(!s.tab().left_on, "hiding it in one tab hides it in all");
            s.window_action("focus_left_bar", window, cx);
            assert_eq!(s.tab().focus, Focus::Bar(Side::Left));
            s.window_action("next_tab", window, cx);
            assert_eq!((s.active, s.tab().focus), (1, Focus::Bar(Side::Left)), "the focus stays on the bar");
            s.window_action("focus_right", window, cx);
            assert!(s.tab().focused_tile().is_some());
            s.window_action("focus_left", window, cx);
            assert_eq!(s.tab().focus, Focus::Bar(Side::Left));
            let snap = s.workspace_snapshot(window, cx);
            assert!(snap.left.as_ref().is_some_and(|b| b.on));
            assert!(snap.tabs.iter().all(|t| t.left.is_none()));
        });
    }

    #[gpui::test]
    fn an_older_workspace_with_a_left_bar_per_tab_restores_the_active_tabs(cx: &mut TestAppContext) {
        use crate::layouts::LayoutNode;
        use crate::tiling::BarMode;
        use crate::workspace::{SavedBar, SavedTab, Workspace};
        let (shell, vcx) = setup(cx);
        let bar = |on| Some(SavedBar { on, mode: BarMode::Stacked, selected: 0, views: vec![LayoutNode::Agents] });
        let tab =
            |left| SavedTab { name: None, root: Some(LayoutNode::Agents), left, right: None, focus: None, zoom: None };
        let ws = Workspace { active: 1, tabs: vec![tab(bar(false)), tab(bar(true))], ..Workspace::default() };
        shell.update_in(vcx, |s, window, cx| {
            assert!(s.restore_workspace(&ws, &[], window, cx));
            assert!(s.tabs.iter().all(|t| t.left_on && t.left.is_some()), "every tab takes the active tab's bar");
        });
    }

    #[gpui::test]
    fn sidebar_selection_tracks_the_focused_session_and_starts_there_on_focus(cx: &mut TestAppContext) {
        use crate::launch::AgentRow;
        let (shell, vcx) = setup(cx);
        one_tile(&shell, vcx, OpenSession::Split, None);
        open(&shell, vcx, "b", None);
        let roster_row = |id: &str, started: i64| AgentRow {
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            id: id.into(),
            cwd: "/tmp/mu".into(),
            title: Some(format!("session {id}")),
            owner: None,
            client: None,
            clients: Vec::new(),
            running: false,
            waiting: false,
            locked: false,
            started,
        };
        let list = shell.update_in(vcx, |s, window, cx| {
            crate::keys::install(cx, &mu_base::config::MuKeys::default());
            s.opts.gui.agent_list = mu_base::config::AgentScope::All;
            s.new_tab(window, cx);
            let t = agent(s, window, cx, "t");
            s.open_session(t, None, window, cx);
            s.window_action("tab_1", window, cx);
            s.roster.local = vec![roster_row("first", 300), roster_row("b", 200), roster_row("t", 100)];
            s.toggle_bar(Side::Left);
            let tile = s.tab().focused_tile().unwrap();
            s.focus_view(Focus::Tile(tile), window, cx);
            s.agent_list().unwrap()
        });
        // Order by started desc: ["first", "b", "t"]; focused tile on tab 1 is "b" (index 1).
        assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 1);
        assert_eq!(shell.read_with(vcx, |s, cx| s.listing(cx).focused), Some("b".into()));

        // Focusing the sidebar starts the cursor on "b", and j moves to "t" without changing the focused tile.
        shell.update_in(vcx, |s, window, cx| {
            s.focus_view(Focus::Bar(Side::Left), window, cx);
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 1);
        vcx.simulate_keystrokes("j");
        assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 2);
        assert_eq!(shell.read_with(vcx, |s, cx| s.listing(cx).focused), Some("b".into()));

        // Leaving the sidebar back to tile "b" snaps the cursor back to "b".
        shell.update_in(vcx, |s, window, cx| {
            let tile = s.tab().last_focused_tile.unwrap();
            s.focus_view(Focus::Tile(tile), window, cx);
        });
        assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 1);

        // Switching to tab 2 follows its focused session "t" (index 2).
        shell.update_in(vcx, |s, window, cx| s.window_action("tab_2", window, cx));
        assert_eq!(shell.read_with(vcx, |s, cx| s.listing(cx).focused), Some("t".into()));
        assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 2);

        // Reordering rows (e.g. "t" becomes newest) keeps the selection on "t" at its new index 0.
        shell.update_in(vcx, |s, _window, cx| {
            s.roster.local = vec![roster_row("first", 300), roster_row("b", 200), roster_row("t", 400)];
            s.push_listing(cx);
        });
        assert_eq!(vcx.read_entity(&list, |l, _| l.agents_state().at), 0);
    }

    #[gpui::test]
    fn an_agent_list_outcome_with_an_override_opens_there(cx: &mut TestAppContext) {
        use crate::views::agents::Outcome;
        let (shell, vcx) = setup(cx);
        one_tile(&shell, vcx, OpenSession::Replace, None);
        let b = shell.update_in(vcx, |s, window, cx| {
            let b = agent(s, window, cx, "b");
            s.opened.insert(b, "row-b".into());
            b
        });
        shell.update_in(vcx, |s, window, cx| {
            s.agents_action(Outcome::OpenAs("row-b".into(), OpenSession::Tab), window, cx);
            assert_eq!((s.tabs.len(), s.active), (2, 1));
            assert_eq!(s.tab().focused_view(), Some(&ViewKind::Session(b)));
        });
    }

    #[gpui::test]
    fn floating_panel_hides_duplicate_tile_header_and_fits_tall_ask(cx: &mut TestAppContext) {
        use mu_base::events::{AskOption, AskQuestion};
        let (shell, vcx) = setup(cx);
        let a = session_tab(&shell, vcx);
        let _b = session_tab(&shell, vcx);
        // Tab 2 (b) is active; tab 1 (a) is hidden in the background with a tall ask dialog.
        let opt = |label: &str, desc: &str| AskOption {
            label: label.into(),
            description: Some(desc.into()),
            preview: None,
            kind: None,
            artifact: None,
        };
        let q = AskQuestion {
            question: "Which layout should the ask dialog use for option images?".into(),
            context: Some(
                "Rendered contact sheets across floating-panel width 680 and dock width 560. \
                 Every scene uses the same 3-option question, each option with a distinct mock screenshot, and B highlighted."
                    .into(),
            ),
            header: Some("Image layout".into()),
            options: vec![
                opt(
                    "A: Side preview card",
                    "The highlighted option's image goes in the existing preview card beside the list. Smallest change to today's dialog. You see one image at a time and compare by moving the highlight.",
                ),
                opt(
                    "B: Large image above list",
                    "Biggest image. Too tall for the floating panel when there's transcript above it (it hits the 620px cap), so the panel sketch leaves the transcript out. Still one image at a time.",
                ),
                opt(
                    "C: Gallery cards",
                    "All options visible at once as thumbnails, so you can compare side by side. Thumbnails are small, descriptions wrap, and it doesn't scale well past 3 or 4 options.",
                ),
                opt(
                    "D: Thumbnails + side preview",
                    "A small thumbnail in each row for comparison, plus the highlighted option's larger image beside the list. Densest; in the 560 dock the text column gets narrow and descriptions wrap to two lines.",
                ),
            ],
            multi: false,
            recommended: Some(3),
            confirm: false,
            skippable: true,
        };
        let (reply, _rx) = oneshot::channel();
        let view_a = session_of(&shell, vcx, a);
        view_a.update_in(vcx, |v, window, cx| {
            v.on_out(SessionOut::Event(AgentEvent::Ask { questions: vec![q], reply }), window, cx);
        });
        act(vcx, "window", "next_request");
        vcx.update(|window, cx| window.draw(cx).clear(cx));

        let panel = vcx.debug_bounds("floating-panel").expect("floating panel is drawn");
        let frame = vcx.debug_bounds("dock-frame").expect("dock frame is drawn");
        let selected = vcx.debug_bounds("dock-row-3").expect("recommended option is drawn");
        let primary = vcx.debug_bounds("dock-primary").expect("Submit button is drawn");
        let composer = vcx.debug_bounds("composer-field").expect("composer is drawn");

        // The floating panel draws its own header, so SessionView must not draw a second tile header inside it.
        if let Some(menu) = vcx.debug_bounds("tile-menu") {
            assert!(
                !panel.contains(&menu.center()),
                "floating panel must not contain a duplicate tile header (menu={menu:?}, panel={panel:?})"
            );
        }

        assert!(selected.size.height > gpui::px(20.0), "the highlighted option must not collapse");
        assert!(
            selected.top() >= frame.top() && selected.bottom() <= primary.top(),
            "highlighted option must fit above the footer ({selected:?}, {frame:?}, {primary:?})"
        );
        assert!(
            primary.bottom() <= frame.bottom(),
            "dock primary button must stay inside dock-frame (primary={primary:?}, frame={frame:?})"
        );
        assert!(
            frame.bottom() <= composer.top(),
            "dock-frame must not overlap composer (frame={frame:?}, composer={composer:?})"
        );
        assert!(
            composer.bottom() <= panel.bottom(),
            "composer must stay inside floating panel (composer={composer:?}, panel={panel:?})"
        );

        // Skip is fixed in the footer even when the choices scroll.
        for _ in 0..2 {
            vcx.simulate_keystrokes("down");
        }
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        // scroll_to_item computes the new scroll offset during paint; the next frame lays out at that offset.
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let frame = vcx.debug_bounds("dock-frame").expect("dock frame is drawn");
        let primary = vcx.debug_bounds("dock-primary").expect("Submit button is drawn");
        assert!(
            primary.bottom() <= frame.bottom(),
            "dock primary button stays inside dock-frame after navigating down (primary={primary:?}, frame={frame:?})"
        );
        let skip = vcx.debug_bounds("dock-row-5").expect("Skip button is drawn");
        assert_eq!(skip.center().y, primary.center().y);
        assert!(skip.right() <= primary.left());

        for _ in 0..5 {
            vcx.simulate_keystrokes("up");
        }
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let first = vcx.debug_bounds("dock-row-0").expect("first option is drawn");
        assert!(first.size.height > gpui::px(20.0));
        assert!(
            first.top() >= frame.top() && first.bottom() <= primary.top(),
            "first option scrolled into view: {first:?}"
        );
    }

    #[gpui::test]
    fn sidebar_focus_allows_new_session_splits_and_session_commands(cx: &mut TestAppContext) {
        let (shell, _seen, vcx) = app_window(cx);
        let key = session_tab(&shell, vcx);
        shell.update_in(vcx, |s, window, cx| {
            s.show_agent_list(window, cx);
            s.focus_view(Focus::Bar(Side::Left), window, cx);
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(shell.read_with(vcx, |s, _| s.tab().focus), Focus::Bar(Side::Left));

        vcx.simulate_keystrokes("cmd-d");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let (note, focused_session, sessions_len) =
            shell.read_with(vcx, |s, _| (s.note.clone(), s.focused_session(), s.sessions.len()));
        assert!(note.is_none(), "cmd-d in sidebar must not refuse: {note:?}");
        assert!(focused_session.is_some() && focused_session != Some(key), "new session is focused");
        assert!(sessions_len >= 2, "a new session was created");

        let active_key = focused_session.unwrap();
        let active_view = session_of(&shell, vcx, active_key);
        let before_thinking = active_view.read_with(vcx, |v, _| v.agent().thinking_default());
        shell.update_in(vcx, |s, window, cx| s.focus_view(Focus::Bar(Side::Left), window, cx));
        vcx.update(|window, cx| {
            window.dispatch_action(Box::new(crate::keys::Run { ctx: "chat", name: "toggle_thinking" }), cx);
        });
        vcx.run_until_parked();
        let after_thinking = active_view.read_with(vcx, |v, _| v.agent().thinking_default());
        assert_ne!(before_thinking, after_thinking, "chat action from sidebar reaches active session");

        let pr_res = shell.update_in(vcx, |s, _, _| s.show_pr());
        assert_eq!(pr_res, Ok(ViewKind::Pr { session: active_key }));
    }
}

// ---------------------------------------------------------------- the Linux menu bar

#[cfg(target_os = "linux")]
mod linux_menu {
    use super::*;

    const TOGGLE: &str = "linux-menu-item-Toggle Left Sidebar";
    const SETTINGS: &str = "linux-menu-item-Settings…";

    fn draw(vcx: &mut VisualTestContext) {
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn drawn(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
        vcx.debug_bounds(selector).is_some()
    }

    fn click(vcx: &mut VisualTestContext, selector: &'static str) {
        let at = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} is drawn")).center();
        vcx.simulate_click(at, gpui::Modifiers::none());
        draw(vcx);
    }

    fn keys(vcx: &mut VisualTestContext, keystrokes: &str) {
        for key in keystrokes.split(' ') {
            vcx.simulate_keystrokes(key);
            draw(vcx);
        }
    }

    /// The app's window with one session, its composer focused, and the left sidebar hidden.
    fn open(cx: &mut TestAppContext) -> (Entity<Shell>, SessionKey, &mut VisualTestContext) {
        let (shell, _seen, vcx) = app_window(cx);
        let key = session_tab(&shell, vcx);
        shell.update_in(vcx, |s, window, cx| s.focus_default(window, cx));
        draw(vcx);
        assert!(!shell.read_with(vcx, |s, _| s.tab().left_on));
        (shell, key, vcx)
    }

    fn composer(shell: &Entity<Shell>, vcx: &mut VisualTestContext, key: SessionKey) -> String {
        session_of(shell, vcx, key).read_with(vcx, |v, cx| v.composer_text(cx))
    }

    #[gpui::test]
    fn settings_reaches_the_app_from_the_mu_menu(cx: &mut TestAppContext) {
        let (shell, seen, vcx) = app_window(cx);
        session_tab(&shell, vcx);
        draw(vcx);
        click(vcx, "linux-menu-mu");
        click(vcx, SETTINGS);
        assert_eq!(*seen.borrow(), [("window", "settings")]);
    }

    #[gpui::test]
    fn edit_menu_targets_the_field_that_had_focus(cx: &mut TestAppContext) {
        let (shell, key, vcx) = open(cx);
        vcx.simulate_input("before");
        click(vcx, "linux-menu-Edit");
        click(vcx, "linux-menu-item-Select All");
        vcx.simulate_input("after");
        assert_eq!(composer(&shell, vcx, key), "after");
    }

    #[gpui::test]
    fn clicking_the_view_menu_shows_and_hides_the_left_sidebar(cx: &mut TestAppContext) {
        let (shell, _key, vcx) = open(cx);
        assert!(!drawn(vcx, TOGGLE), "no menu is open at the start");

        click(vcx, "linux-menu-View");
        click(vcx, TOGGLE);
        assert!(shell.read_with(vcx, |s, _| s.tab().left_on), "the item opens the hidden sidebar");
        assert!(!drawn(vcx, TOGGLE), "choosing an item closes the menu");

        click(vcx, "linux-menu-View");
        click(vcx, TOGGLE);
        assert!(!shell.read_with(vcx, |s, _| s.tab().left_on));

        click(vcx, "linux-menu-View");
        assert!(drawn(vcx, TOGGLE));
        click(vcx, "linux-menu-View");
        assert!(!drawn(vcx, TOGGLE), "clicking the open menu's title closes it");
        assert!(!shell.read_with(vcx, |s, _| s.tab().left_on));
    }

    #[gpui::test]
    fn f10_opens_the_first_menu_and_escape_gives_the_keys_back(cx: &mut TestAppContext) {
        let (shell, key, vcx) = open(cx);
        keys(vcx, "f10");
        assert!(drawn(vcx, SETTINGS), "F10 opens the first menu");

        keys(vcx, "escape");
        assert!(!drawn(vcx, SETTINGS), "Esc closes the menu");
        assert!(!shell.read_with(vcx, |s, _| s.tab().left_on));
        vcx.simulate_input("hi");
        assert_eq!(composer(&shell, vcx, key), "hi", "the composer has the keys again");
    }

    #[gpui::test]
    fn a_session_update_does_not_send_the_draft_when_choosing_an_item(cx: &mut TestAppContext) {
        let (shell, key, vcx) = open(cx);
        vcx.simulate_input("unfinished");
        click(vcx, "linux-menu-View");
        keys(vcx, "down down");
        session_of(&shell, vcx, key).update_in(vcx, |v, window, cx| {
            v.on_out(SessionOut::Event(AgentEvent::Notice("update".into())), window, cx);
        });
        draw(vcx);
        keys(vcx, "enter");
        assert_eq!(composer(&shell, vcx, key), "unfinished");
        assert!(shell.read_with(vcx, |s, _| s.tab().left_on));
    }

    #[gpui::test]
    fn the_menu_bar_is_driven_by_arrows_and_enter(cx: &mut TestAppContext) {
        let (shell, key, vcx) = open(cx);
        // mu, File, Edit, View.
        keys(vcx, "f10 right right right");
        assert!(drawn(vcx, TOGGLE), "Right moves to the next menu");
        keys(vcx, "left");
        assert!(!drawn(vcx, TOGGLE), "Left moves to the previous menu");
        keys(vcx, "right down down enter");
        assert!(shell.read_with(vcx, |s, _| s.tab().left_on), "Enter runs the selected item");
        assert!(!drawn(vcx, TOGGLE), "and closes the menu");
        assert_eq!(composer(&shell, vcx, key), "", "the menu's keys do not reach the composer");
    }

    #[gpui::test]
    fn a_narrow_window_has_one_menu_button_that_reaches_the_view_menu(cx: &mut TestAppContext) {
        let (shell, _key, vcx) = open(cx);
        vcx.simulate_resize(gpui::size(gpui::px(960.0), gpui::px(800.0)));
        draw(vcx);
        assert!(drawn(vcx, "linux-menu-View"));
        assert!(!drawn(vcx, "linux-menu-Menu"));

        for _ in 0..10 {
            act(vcx, "window", "zoom_in");
        }
        draw(vcx);
        assert!(!drawn(vcx, "linux-menu-View"), "the bar is collapsed");
        click(vcx, "linux-menu-Menu");
        click(vcx, "linux-menu-item-View");
        click(vcx, TOGGLE);
        assert!(shell.read_with(vcx, |s, _| s.tab().left_on));
        assert!(!drawn(vcx, TOGGLE));

        click(vcx, "linux-menu-Menu");
        assert!(drawn(vcx, "linux-menu-item-View"));
        keys(vcx, "escape");
        assert!(!drawn(vcx, "linux-menu-item-View"), "Esc closes the compact menu");
    }
}
