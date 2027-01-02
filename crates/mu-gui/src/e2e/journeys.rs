//! The user's journeys through the real app. One test each.

use super::*;
use gpui::{TestAppContext, px};

mod add_remote;
mod lifecycle;
mod model_journey;
mod onboarding;
mod quotas;
mod role_failover;
mod transcript_context;

fn wait_for_reply(app: &mut App, view: &Entity<SessionView>, what: &str, text: &str) {
    app.wait_for(what, |app| app.vcx.read_entity(view, |v, _| !v.running() && v.transcript_text().contains(text)));
}

#[gpui::test]
fn status_quotas_collapse_and_reopen_limits_without_a_session(cx: &mut TestAppContext) {
    let env = Env::new("", model());
    let now = mu_base::message::now_ms();
    let accounts = ["anthropic", "openai-codex", "google-gemini-cli"].map(|provider| {
        json!({
            "provider": provider, "source": "gateway", "fetched_at": now,
            "limits": (["5h", "7d"].map(|label| json!({
                "id": label, "label": label, "window_id": label, "used_fraction": 0.34,
                "resets_at": now + 13_400_000
            })))
        })
    });
    std::fs::create_dir_all(env.home.join("usage")).unwrap();
    std::fs::write(env.home.join("usage/limits.json"), json!({"fetched_at":now,"accounts":accounts}).to_string())
        .unwrap();
    let mut app = App::launch(cx);
    app.vcx.simulate_resize(gpui::size(px(1500.), px(800.)));
    app.wait_for("all provider quotas", |app| {
        app.bounds("status-quotas").is_some() && app.bounds("status-more-quotas").is_none()
    });
    app.vcx.simulate_resize(gpui::size(px(560.), px(800.)));
    app.wait_for("extra providers collapsed", |app| app.bounds("status-more-quotas").is_some());
    assert!(app.bounds("status-more-quotas").unwrap().right() <= px(560.));
    app.click("status-quotas");
    app.wait_for("Limits", |app| app.bounds("usage-limits").is_some());
    app.press("c");
    app.wait_for("Cost", |app| app.bounds("usage-cost").is_some());
    app.click("status-quotas");
    app.wait_for("back to Limits", |app| app.bounds("usage-limits").is_some());
}

#[gpui::test]
fn usage_is_operable_by_keyboard_and_shows_a_sessionless_hosts_usage(cx: &mut TestAppContext) {
    use mu_base::wire::{AgentLine, ClientLine, WIRE, to_line};
    use mu_common::text::sh_quote;
    use mu_front::host::usage::{USAGE, UsageArgs, UsageModel, UsageRange, UsageReply, UsageStats, UsageTotals};
    use mu_front::host::{HostInfo, encode};

    let hello = to_line(&AgentLine::Hello {
        wire: WIRE,
        min_wire: None,
        version: "test".into(),
        host: encode(&HostInfo::default()),
        codec: None,
    });
    let reply = |id| {
        to_line(&AgentLine::HostReply {
            id,
            result: Ok(encode(&UsageReply {
                host: "usage-host".into(),
                stats: UsageStats {
                    totals: UsageTotals { replies: 60, cost: 30.0, input: 6_000, ..Default::default() },
                    models: (0..60)
                        .map(|i| UsageModel {
                            model: format!("model-{i}"),
                            provider: "anthropic".into(),
                            totals: UsageTotals { replies: 1, cost: 0.5, input: 100, ..Default::default() },
                        })
                        .collect(),
                    ..Default::default()
                },
                limits: None,
                limits_error: Some("gateway: could not reach the provider. ".repeat(24)),
            })),
        })
    };
    let host = format!(
        "read -r hello; printf '%s\\n' {}; read -r cached; printf '%s\\n' {}; \
         read -r fresh; printf '%s\\n' \"$fresh\" >> \"$MU_HOME/usage-requests\"; printf '%s\\n' {}",
        sh_quote(&hello),
        sh_quote(&reply(u64::MAX - 1)),
        sh_quote(&reply(u64::MAX - 2)),
    );
    let sources = json!([["/usr/bin/printf", "%s\\n", json!({"remote": "usage-host", "host": host}).to_string()]]);
    let env = Env::new(&format!("[sessions]\nsources = {sources}\n"), model());
    let requests = env.home.join("usage-requests");
    let completed = |range| {
        std::fs::read_to_string(&requests)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<ClientLine>(line).ok())
            .filter_map(|line| match line {
                ClientLine::Host { call, args, .. } if call == USAGE => serde_json::from_value::<UsageArgs>(args).ok(),
                _ => None,
            })
            .filter(|args| !args.limits_only && args.range == range && args.refresh_limits)
            .count()
    };
    let mut app = App::launch(cx);
    app.press("alt-x");
    app.type_text("Usage");
    app.press("enter");
    app.wait_for("Usage limits with the default range loaded", |app| {
        completed(UsageRange::Days7) == 1
            && app.bounds("usage-limits").is_some()
            && app.bounds("usage-refreshing").is_none()
    });
    let notice = app.bounds("limits-note-1").or_else(|| app.bounds("limits-note-0")).expect("refresh error");
    assert!(notice.size.height <= app.bounds("usage-refresh").unwrap().size.height);
    app.press("tab");
    app.wait_for("Cost table from the sessionless host", |app| {
        app.bounds("usage-cost").is_some() && app.bounds("usage-by-model").is_some()
    });
    app.press("shift-tab");
    app.wait_for("Shift+Tab goes back to Limits", |app| app.bounds("usage-limits").is_some());
    app.press("c");
    app.wait_for("C selects Cost", |app| app.bounds("usage-cost").is_some());
    app.press("1 t");
    app.wait_for("Tokens table after changing to 24h", |app| {
        completed(UsageRange::Hours24) == 1
            && app.bounds("usage-tokens").is_some()
            && app.bounds("usage-by-model").is_some()
            && app.bounds("usage-refreshing").is_none()
    });
    let top = app.bounds("usage-by-model").expect("the Tokens table").origin.y;
    app.press("down");
    app.wait_for("Usage scrolls down", |app| app.bounds("usage-by-model").is_some_and(|b| b.origin.y < top));
    app.press("home");
    app.wait_for("Usage scrolls back to the top", |app| {
        app.bounds("usage-by-model").is_some_and(|b| b.origin.y == top)
    });
    app.press("r");
    app.wait_for("Usage refreshes without changing the tab or range", |app| {
        completed(UsageRange::Hours24) == 2
            && app.bounds("usage-tokens").is_some()
            && app.bounds("usage-by-model").is_some()
            && app.bounds("usage-refreshing").is_none()
    });
    let built = crate::pane::draws("usage-panel");
    assert!(built > 0);
    app.shell.update(&mut app.vcx, |_, cx| cx.notify());
    app.vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(crate::pane::draws("usage-panel"), built, "a shell redraw should not rebuild Usage");
    app.press("escape");
    app.wait_for("Escape closes Usage", |app| app.bounds("usage").is_none());
    app.press("r");
    let draft = app.newest_session();
    app.vcx.read_entity(&draft, |v, cx| assert_eq!(v.composer_text(cx), "r"));
    assert!(env.agents().is_empty());
}

/// The fake model: a prompt that says `run it` calls `bash` (which asks), the result of a call is answered, and
/// anything else gets a greeting.
fn model() -> Say {
    Arc::new(|body: &str| {
        // The body holds the whole conversation: a call is wanted while the `run it` prompts outnumber the results.
        let wanted = body.matches("run it").count();
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results < wanted {
            tool_reply(
                &format!("t{wanted}"),
                "bash",
                &json!({"command": "echo e2e-ran > made-by-the-test; echo e2e-said-this"}),
            )
        } else if results > 0 && body.matches("the terminal said it").count() < results {
            text_reply("the terminal said it")
        } else {
            text_reply("hello from the fake")
        }
    })
}

fn env() -> Env {
    Env::new("[permissions]\nmode = \"ask\"\n", model())
}

#[gpui::test]
fn typed_usage_opens_the_view_from_a_draft(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/usage");
    app.wait_for("Usage from a draft", |app| app.bounds("usage-limits").is_some());
    assert!(env.agents().is_empty(), "/usage starts no agent");
}

#[gpui::test]
fn a_local_handoff_leaves_the_brief_unsent_in_the_composer(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Document the importer");
    wait_for_reply(&mut app, &view, "the first reply", "hello from the fake");
    let before = env.agents();
    assert_eq!(before.len(), 1);
    let original = &before[0].id;
    send(&mut app, "/handoff --local");
    app.wait_for("the handoff draft", |app| {
        app.vcx.read_entity(&view, |v, cx| v.composer_text(cx).starts_with("# Handoff brief"))
    });
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    app.wait_for("discovery to see the new session instead of the original", |app| {
        app.vcx.read_entity(&hub, |h, _| {
            let rows = &h.roster().local;
            rows.len() == 1 && rows[0].id != *original
        })
    });
    let fresh = app.vcx.read_entity(&hub, |h, _| h.roster().local[0].id.clone());
    app.wait_for("the agent to report the new session on its open connection", |app| {
        app.vcx.read_entity(&view, |v, _| v.session_id().as_deref() == Some(fresh.as_str()))
    });
    app.vcx.read_entity(&view, |v, cx| {
        let brief = v.composer_text(cx);
        assert!(brief.contains("Document the importer"), "{brief}");
        assert!(!brief.contains("hello from the fake"), "{brief}");
        assert!(!v.running());
        assert_eq!(v.agent_id(), Some(fresh.as_str()), "the same tile follows the new session");
        assert_eq!(v.phase(), crate::binding::Phase::Live);
        let transcript = v.transcript_text();
        assert!(transcript.contains("review the handoff brief"), "{transcript}");
        assert!(!transcript.contains("Document the importer"), "{transcript}");
        assert!(!transcript.contains("hello from the fake"), "{transcript}");
        assert!(!transcript.contains("# Handoff brief"), "{transcript}");
    });
    assert_eq!(env.agents()[0].cwd, before[0].cwd);
    app.wait_for("the app to track its agent under the new id", |_| env.started().contains(&fresh));

    view.update_in(&mut app.vcx, |v, window, cx| v.reconnect_now(window, cx));
    app.wait_for("the tile to reconnect to the new session with the unsent brief", |app| {
        app.vcx.read_entity(&view, |v, cx| {
            v.ready()
                && v.phase() == crate::binding::Phase::Live
                && v.composer_text(cx).starts_with("# Handoff brief")
                && !v.transcript_text().contains("review the handoff brief")
        })
    });
    app.press("enter");
    wait_for_reply(&mut app, &view, "the new session to answer the brief", "hello from the fake");
    app.vcx.read_entity(&view, |v, _| assert_eq!(v.transcript_text().matches("# Handoff brief").count(), 1));
}

/// Sends `text` from the composer.
fn send(app: &mut App, text: &str) {
    app.type_text(text);
    app.press("enter");
}

#[gpui::test]
fn reporting_and_retrying_a_live_model_request_keeps_the_same_turn(cx: &mut TestAppContext) {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PROMPT: &str = "Explain what the reconnect handler preserves.";
    const REPLY: &str = "The handler keeps the session and its draft.";
    let requests = Arc::new(AtomicUsize::new(0));
    let received = requests.clone();
    let (release, stalled) = std::sync::mpsc::channel::<()>();
    let stalled = Mutex::new(stalled);
    let _env = Env::new(
        "[permissions]\nmode = \"ask\"\n",
        Arc::new(move |body| {
            if is_title_request(body) {
                return text_reply("Reconnect handler");
            }
            if received.fetch_add(1, Ordering::SeqCst) < 3 {
                let _ = stalled.lock().unwrap().recv_timeout(Duration::from_secs(15));
            }
            text_reply(REPLY)
        }),
    );
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, PROMPT);
    app.wait_for("the first model request", |app| {
        requests.load(Ordering::SeqCst) == 1 && app.vcx.read_entity(&view, |v, _| v.ready() && v.running())
    });
    send(&mut app, "/debug request");
    app.wait_for("the diagnostics while the model is waiting", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("waiting for a response"))
    });

    app.press("f5");
    app.wait_for("F5 to resend the request", |_| requests.load(Ordering::SeqCst) == 2);
    app.press("alt-r");
    app.wait_for("Alt+R to resend in chat", |_| requests.load(Ordering::SeqCst) == 3);
    app.press("f5");
    wait_for_reply(&mut app, &view, "the retried request to finish", REPLY);
    drop(release);
    assert_eq!(requests.load(Ordering::SeqCst), 4);
    app.vcx.read_entity(&view, |v, _| assert_eq!(v.transcript_text().matches(PROMPT).count(), 1));
}

#[gpui::test]
fn restarting_a_stream_removes_its_committed_partial_reply(cx: &mut TestAppContext) {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PROMPT: &str = "Explain reconnect.";
    const PARTIAL: &str = "A first paragraph from the abandoned attempt.";
    const REPLY: &str = "The replacement reply.";
    let requests = Arc::new(AtomicUsize::new(0));
    let received = requests.clone();
    let (release, stalled) = std::sync::mpsc::channel::<()>();
    let stalled = Mutex::new(stalled);
    let _env = Env::streaming("", move |body, sock| {
        if is_title_request(body) {
            let events = text_reply("Reconnect");
            let _ = write_events(sock, &events, events.len());
        } else if received.fetch_add(1, Ordering::SeqCst) == 0 {
            let events = text_reply(&format!("{PARTIAL}\n\nAnother paragraph still streaming."));
            let (prefix, _) = events.split_once("event: content_block_stop").unwrap();
            let _ = write_events(sock, prefix, events.len());
            let _ = stalled.lock().unwrap().recv_timeout(Duration::from_secs(15));
        } else {
            let events = text_reply(REPLY);
            let _ = write_events(sock, &events, events.len());
        }
    });
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, PROMPT);
    app.wait_for("the first paragraph committed while the first attempt is still running", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.running() && v.transcript_text().contains(PARTIAL))
    });
    app.press("f5");
    wait_for_reply(&mut app, &view, "the replacement reply", REPLY);
    drop(release);
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    app.vcx.read_entity(&view, |v, _| {
        let transcript = v.transcript_text();
        assert_eq!(transcript.matches(PROMPT).count(), 1, "{transcript}");
        assert!(!transcript.contains(PARTIAL), "{transcript}");
        assert!(!transcript.contains("Another paragraph still streaming"), "{transcript}");
    });
}

#[gpui::test]
fn launch_message_reply_approval_and_quit_leave_no_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    // the window opens on a draft: no agent runs yet, and the chips show what one will start with
    assert!(env.agents().is_empty(), "launching starts no agent");
    assert!(app.vcx.read_entity(&view, |v, _| v.is_draft()));
    send_first_turn(&mut app, &view);
    let started = env.agents();
    assert_eq!(started.len(), 1, "one agent runs");
    assert_eq!(started[0].owner.as_deref(), Some(format!("gui:{}", std::process::id()).as_str()));
    app.vcx.read_entity(&view, |v, _| {
        let s = &v.agent().status;
        assert_eq!(s.model_id, "anthropic/claude-sonnet-5-5", "the chip's model is the agent's");
        assert_eq!(format!("{:?}", s.permissions), "Ask", "the chip's mode is the agent's");
        let transcript = v.transcript_text();
        assert_eq!(transcript.lines().filter(|line| *line == "hi").count(), 1, "the prompt shows once: {transcript}");
    });

    // a call that asks: answered by key
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    // `y` highlights Allow once, Enter chooses it
    app.press("y enter");
    app.wait_for("the completed result", |app| {
        app.vcx.read_entity(&view, |v, _| !v.running() && v.transcript_text().contains("the terminal said it"))
    });
    assert!(env.work.path().join("made-by-the-test").exists(), "the approved call ran in the tile's directory");

    // a second call, answered by clicks: the row highlights Allow once, the primary button chooses it
    std::fs::remove_file(env.work.path().join("made-by-the-test")).unwrap();
    send(&mut app, "run it");
    app.wait_for("the approval to click", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.wait_for("the buttons to be laid out", |app| app.bounds("dock-primary").is_some());
    app.click("dock-row-0");
    app.click("dock-primary");
    app.wait_for("the second completed result", |app| {
        app.vcx
            .read_entity(&view, |v, _| !v.running() && v.transcript_text().matches("the terminal said it").count() == 2)
    });
    assert!(env.work.path().join("made-by-the-test").exists(), "a click on Allow once ran the call");

    // quit with a request waiting: the alert asks, and Stop Agents and Quit stops the agent
    send(&mut app, "run it");
    app.wait_for("the second approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("cmd-q");
    app.wait_for("the quit alert", |app| app.vcx.has_pending_prompt());
    app.vcx.simulate_prompt_answer("Stop Agents and Quit");
    app.wait_for("mu agent list to be empty after Stop Agents and Quit", |_| env.agents().is_empty());
    let started = env.started();
    assert!(started.ids().is_empty(), "started.json forgot the agent: {:?}", started.ids());
}

/// Two calls that ask, one after the other in one turn: the second notifies again once the first was answered.
#[gpui::test]
fn each_approval_in_a_turn_notifies_once_the_one_before_was_answered(cx: &mut TestAppContext) {
    let model: Say = Arc::new(|body: &str| {
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results < 2 {
            tool_reply(&format!("t{results}"), "bash", &json!({"command": format!("echo call > made-{results}")}))
        } else {
            text_reply("both ran")
        }
    });
    let env = Env::new("[permissions]\nmode = \"ask\"\n", model);
    let mut app = App::launch(cx);
    let view = app.session();
    let notices = std::rc::Rc::new(std::cell::Cell::new(0));
    let sink = notices.clone();
    let _sub = app.vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &crate::session::SessionEvent, _| {
            if let crate::session::SessionEvent::Notify { kind: mu_base::config::NotifyKind::Request, .. } = ev {
                sink.set(sink.get() + 1);
            }
        })
    });
    send(&mut app, "run both");
    for n in 0..2 {
        app.wait_for("an approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
        assert_eq!(notices.get(), n + 1, "approval {n} notifies");
        app.press("y enter");
        let made = env.work.path().join(format!("made-{n}"));
        app.wait_for("the approved call to run", |_| made.exists());
    }
    wait_for_reply(&mut app, &view, "the reply after both calls", "both ran");
}

#[gpui::test]
fn live_windows_and_palettes_share_one_watch_and_only_all_loads_ended_sessions(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"live\"\n", model());
    let sessions = env.home().session_dir(env.work.path());
    std::fs::create_dir_all(&sessions).unwrap();
    let ended = sessions.join("2026-11-30_ended.jsonl");
    let slot = r#"{"type":"title","v":1,"title":"Ended conversation"}"#;
    let header = json!({"type":"session","version":3,"id":"ended","cwd":env.work.path()});
    std::fs::write(&ended, format!("{slot:255}\n{header}\n")).unwrap();
    let wrapper = env.home.join("count-listings");
    mu_testutil::write_executable(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ \"$1 $2\" = 'agent list' ]; then printf '%s\\n' \"$*\" >> \"$MU_HOME/listings\"; fi\nexec '{}' \"$@\"\n",
            env.mu.display()
        ),
    );
    // SAFETY: Env holds the environment lock and restores MU_BIN on drop.
    unsafe { std::env::set_var("MU_BIN", &wrapper) };
    let mut app = App::launch(cx);
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    app.wait_for("the initial live list", |app| app.vcx.read_entity(&hub, |h, _| h.roster().local_listed));
    let mut second = app.open_window(cx, None);
    second.press("cmd-p");
    let id = env.start_agent(&launch::AgentStart::default());
    let list = app.shell.read_with(&app.vcx, |s, _| s.agent_list()).unwrap();
    app.wait_for("the new agent in Live", |app| app.vcx.read_entity(&list, |v, _| v.agents_shown() == [id.clone()]));
    second.press("escape");
    app.vcx.executor().advance_clock(crate::limits::RECENT_EVERY * 2);
    app.drain();
    let archived =
        |h: &crate::hub::Hub| h.roster().stored.iter().any(|r| r.group == mu_base::lifecycle::Group::Archived);
    assert!(app.vcx.read_entity(&hub, |h, _| !archived(h)), "Live does not load the archived sessions");
    let all = list_of_all(&mut app);
    app.wait_for("All to include the ended conversation", |app| {
        app.vcx.read_entity(&all, |v, _| v.agents_shown().iter().any(|key| key == "ended"))
    });
    assert_eq!(std::fs::read_to_string(env.home.join("listings")).unwrap(), "agent list --json --watch\n");
}

#[gpui::test]
fn the_agent_list_filters_and_terminates(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the tile to attach to its agent", |app| app.vcx.read_entity(&view, |v, _| v.ready()));
    let first = app.vcx.read_entity(&view, |v, _| v.agent_id().map(str::to_string)).expect("the attached agent's id");
    let second = env.start_agent(&launch::AgentStart::default());
    let list = list_of_all(&mut app);
    app.wait_for("both live agents in the list", |app| {
        app.vcx.read_entity(&list, |l, _| {
            let shown = l.agents_shown();
            shown.len() == 2 && shown.contains(&first) && shown.contains(&second)
        })
    });

    // the list takes the keys: Ctrl+X Left moves the focus from the session to the bar on its left
    app.press("ctrl-x left");
    app.wait_for("the list to have the focus", |app| app.vcx.update(|w, cx| list.read(cx).has_focus(w)));

    // `/` opens Find and is not part of the filter; a filter that holds nothing hides the rows; Esc brings them back
    app.press("/");
    app.press("z z");
    assert_eq!(app.vcx.read_entity(&list, |l, _| l.agents_shown().len()), 0);
    app.press("backspace backspace");
    assert_eq!(app.vcx.read_entity(&list, |l, _| l.agents_shown().len()), 2, "Backspace undoes the filter");
    app.press("z escape");
    assert_eq!(app.vcx.read_entity(&list, |l, _| l.agents_shown().len()), 2, "Esc leaves Find with the rows back");

    // `S` stops the selected agent immediately.
    let selected = app.vcx.read_entity(&list, |l, _| l.agents_shown()[l.agents_state().at].clone());
    app.press("shift-s");
    assert!(!app.vcx.has_pending_prompt(), "stopping an agent asks no confirmation");
    app.wait_for("the selected agent to be gone", |_| !env.agents().iter().any(|a| a.id == selected));
    assert_eq!(env.agents().len(), 1, "the other agent runs on");
}

#[gpui::test]
fn stop_agent_closes_only_its_split_without_an_idle_prompt(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let first = app.session();
    app.press("ctrl-x 3");
    let second = app.newest_session();
    send(&mut app, "hello");
    wait_for_reply(&mut app, &second, "the agent to reply", "hello from the fake");
    second.update_in(&mut app.vcx, |_, _, cx| cx.emit(crate::session::SessionEvent::StopAgent));
    app.wait_for("the split to close", |app| app.shell.read_with(&app.vcx, |s, _| s.session_views().len() == 1));
    assert_eq!(app.session(), first);
    assert!(!app.vcx.has_pending_prompt());
    assert!(env.agents().is_empty());
}

#[gpui::test]
fn new_tabs_splits_and_closed_tiles_start_no_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let tabs = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.tab_count());
    let tiles = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.session_views().len());
    app.press("cmd-t");
    assert_eq!((tabs(&mut app), tiles(&mut app)), (2, 2), "a new tab holds a draft");
    app.press("ctrl-x 3");
    assert_eq!(tiles(&mut app), 3, "a split makes a draft");
    app.press("cmd-w");
    app.press("cmd-w");
    assert_eq!(tiles(&mut app), 1, "closing the drafts costs nothing");
    // a start would be background work: all of it has run
    app.drain();
    assert!(env.agents().is_empty(), "no draft started an agent: {:?}", env.agents());
}

/// The Mac keyboard is the default on Linux: Super (Cmd) opens a tab and Ctrl+digit goes to one, and the Ctrl+Shift
/// alternative still works.
#[gpui::test]
fn the_mac_shortcuts_drive_the_window_and_the_ctrl_shift_ones_stay(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let tabs = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| (s.tab_count(), s.active_tab()));
    app.press("cmd-t");
    app.press("ctrl-shift-t");
    assert_eq!(tabs(&mut app), (3, 2), "Cmd+T and Ctrl+Shift+T each open a tab");
    app.press("ctrl-1");
    assert_eq!(tabs(&mut app), (3, 0), "Ctrl+1 is tab 1");
    app.press("ctrl-3");
    assert_eq!(tabs(&mut app), (3, 2), "Ctrl+3 is tab 3");
}

#[gpui::test]
fn native_keyboard_uses_the_hosts_tab_shortcuts(cx: &mut TestAppContext) {
    let _env = Env::new("[gui]\nkeyboard = 'native'\n", model());
    let mut app = App::launch(cx);
    app.press("ctrl-shift-t");
    app.press(if cfg!(target_os = "macos") { "ctrl-1" } else { "alt-1" });
    assert_eq!(app.shell.read_with(&app.vcx, |s, _| (s.tab_count(), s.active_tab())), (2, 0));
}

#[gpui::test]
fn the_setup_panels_text_field_edits_like_a_native_one_and_the_flow_reads_its_text(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/login");
    app.wait_for("the sign-in list", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_loaded()));
    let rows = app.shell.read_with(&app.vcx, |s, _| s.setup_rows());
    let custom = rows.iter().position(|r| r.contains("custom endpoint")).unwrap_or_else(|| panic!("{rows:?}"));
    app.press(&"down ".repeat(custom));
    app.press("enter");
    // the endpoint's form: a row asks for its text in a field of its own
    app.wait_for("the form", |app| app.bounds("setup-row-0").is_some());
    app.press("enter");
    app.wait_for("a text field", |app| app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx).is_some()));
    app.type_text("some words");
    app.press("alt-backspace");
    assert_eq!(app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx)), Some("some ".into()));
    assert_eq!(
        app.shell.read_with(&app.vcx, |s, _| s.setup_plain_text()),
        Some("some ".into()),
        "the flow's text follows the field"
    );
    app.press("ctrl-a");
    app.type_text("a ");
    assert_eq!(app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx)), Some("a some ".into()));
    app.press("cmd-a");
    app.type_text("new");
    assert_eq!(app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx)), Some("new".into()));
    app.press("escape");
    assert_eq!(app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx)), None, "Esc leaves the field");
}

#[gpui::test]
fn a_click_on_a_row_of_the_setup_panel_chooses_it(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/theme");
    app.wait_for("the theme picker", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    app.wait_for("its rows", |app| app.bounds("setup-row-1").is_some());
    app.click("setup-row-1");
    assert!(!app.shell.read_with(&app.vcx, |s, _| s.setup_open()), "choosing a theme by click closes the picker");
}

fn send_first_turn(app: &mut App, view: &Entity<SessionView>) {
    send(app, "hi");
    // Reply text can appear before TurnEnd; another submission still steers until then.
    app.wait_for("the completed reply", |app| {
        app.vcx.read_entity(view, |v, _| !v.running() && v.transcript_text().contains("hello from the fake"))
    });
}

/// A session with a prompt and the fake's reply on screen.
fn a_short_conversation(app: &mut App) -> Entity<SessionView> {
    let view = app.session();
    send_first_turn(app, &view);
    app.wait_for("the blocks to be laid out", |app| {
        app.bounds("block-prompt").is_some() && app.bounds("block-reply").is_some()
    });
    view
}

#[gpui::test]
fn dragging_over_blocks_selects_them_and_cmd_c_copies_them(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    a_short_conversation(&mut app);
    let (from, to) = (app.bounds("block-prompt").unwrap().center(), app.bounds("block-reply").unwrap().center());
    app.drag(from, to);
    app.press("cmd-c");
    assert_eq!(app.clipboard().as_deref(), Some("hi\n\nhello from the fake"), "the blocks, in order");
    // a click elsewhere lets go: the key is the composer's again, which has nothing selected to copy
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
    app.vcx.simulate_click(from, gpui::Modifiers::none());
    app.press("cmd-c");
    assert_eq!(app.clipboard().as_deref(), Some("kept"), "a click clears the selection");
}

#[gpui::test]
fn typing_after_a_drag_select_reaches_the_composer(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    let (from, to) = (app.bounds("block-prompt").unwrap().center(), app.bounds("block-reply").unwrap().center());
    app.drag(from, to);
    app.type_text("abc");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "abc", "the selection did not take the keys"));
}

#[gpui::test]
fn the_context_menu_copies_a_block_and_quotes_it_in_the_reply(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    let at = app.bounds("block-reply").unwrap().center();
    let none = gpui::Modifiers::none();
    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the menu", |app| app.bounds("context-copy-block").is_some());
    assert!(app.bounds("context-open").is_none(), "a reply has no output to open in a tile");
    app.click("context-copy-block");
    assert_eq!(app.clipboard().as_deref(), Some("hello from the fake"));
    assert!(app.bounds("context-copy-block").is_none(), "choosing an item closes the menu");

    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the menu again", |app| app.bounds("context-quote").is_some());
    app.click("context-quote");
    app.vcx.read_entity(&view, |v, cx| {
        assert!(v.composer_text(cx).contains("hello from the fake"), "the block is quoted in the composer");
    });
}

// Taller than the test window even at 2× display scale, so Fit differs from Actual Size.
const PICTURE_WIDTH: u32 = 2400;
const PICTURE_HEIGHT: u32 = 2000;

fn png_of(width: u32, height: u32) -> Vec<u8> {
    use image::ImageEncoder as _;

    let picture = image::GrayImage::from_fn(width, height, |x, y| {
        image::Luma([if (x / 100 + y / 100) % 2 == 0 { 64 } else { 192 }])
    });
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(picture.as_raw(), width, height, image::ExtendedColorType::L8)
        .unwrap();
    png
}

fn picture_png() -> Vec<u8> {
    png_of(PICTURE_WIDTH, PICTURE_HEIGHT)
}
#[gpui::test]
fn folded_tool_group_reports_how_many_calls_failed(cx: &mut TestAppContext) {
    const REPLY: &str = "Finished checking the files.";
    let say: Say = Arc::new(|body| {
        if is_title_request(body) {
            return text_reply("Check files");
        }
        match body.matches("\"type\":\"tool_result\"").count() {
            0 => tool_reply("read-a", "read", &json!({"path": "notes.md"})),
            1 => tool_reply("read-b", "read", &json!({"path": "missing.md"})),
            2 => tool_reply("search", "grep", &json!({"pattern": "notes", "path": "notes.md"})),
            3 => tool_reply("command", "bash", &json!({"command": "echo checked"})),
            _ => text_reply(REPLY),
        }
    });
    let env = Env::new("[permissions]\nmode = \"yolo\"\n", say);
    std::fs::write(env.work.join("notes.md"), "Check these notes.\n").unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Check the files.");
    app.wait_for("the completed reply", |app| {
        app.vcx.read_entity(&view, |v, _| !v.agent().busy() && v.transcript_text().contains(REPLY))
    });

    app.press("ctrl-shift-r end up y");
    assert_eq!(app.clipboard().as_deref(), Some("4 tool calls · 1 of 4 failed"));
}

#[gpui::test]
fn browse_transcript_explores_and_copies_folded_work(cx: &mut TestAppContext) {
    const COMMAND: &str = "echo outline-check-passed";
    const REPLY: &str = "The outline check passed.";
    let say: Say = Arc::new(|body| {
        if is_title_request(body) {
            return text_reply("Outline check");
        }
        match body.matches("\"type\":\"tool_result\"").count() {
            0 => tool_reply("outline-read-a", "read", &json!({"path": "outline.md"})),
            1 => tool_reply("outline-read-b", "read", &json!({"path": "keyboard.md"})),
            2 => tool_reply("outline-search", "grep", &json!({"pattern": "transcript_alias", "path": "bindings.toml"})),
            3 => tool_reply("outline-check", "bash", &json!({"command": COMMAND})),
            _ => text_reply(REPLY),
        }
    });
    let env = Env::new("[permissions]\nmode = \"yolo\"\n", say);
    std::fs::write(env.work.join("outline.md"), "Browse completed work.\n").unwrap();
    std::fs::write(env.work.join("keyboard.md"), "The shortcut opens Browse Transcript.\n").unwrap();
    std::fs::write(env.work.join("bindings.toml"), "transcript_alias = 'browse'\n").unwrap();

    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Read the outline and verify the keyboard notes.");
    app.wait_for("the completed reply", |app| {
        app.vcx.read_entity(&view, |v, _| !v.agent().busy() && v.transcript_text().contains(REPLY))
    });

    // Clear the clipboard before each probe so a key that did nothing cannot pass with stale text.
    let copy = |app: &mut App, keys: &str| {
        app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
        app.press(keys);
        app.clipboard().unwrap_or_default()
    };
    app.press("ctrl-shift-r end");
    assert_eq!(copy(&mut app, "y"), REPLY);
    let work = copy(&mut app, "up y");
    assert!(work.starts_with("4 tool calls"), "expected one compact work row: {work:?}");
    assert!(work.lines().count() == 1 && !work.contains(COMMAND), "summary, not output: {work:?}");
    let command = format!("$ {COMMAND}\noutline-check-passed");
    let subtree = copy(&mut app, "shift-y");
    let source_pos =
        |source: &str| subtree.find(source).unwrap_or_else(|| panic!("missing {source:?} from subtree: {subtree:?}"));
    let sources = ["outline.md", "keyboard.md", "transcript_alias", command.as_str()].map(source_pos);
    assert!(sources.windows(2).all(|pair| pair[0] < pair[1]), "sources stay in transcript order: {subtree:?}");
    assert_eq!(subtree.matches(command.as_str()).count(), 1, "the command and its output appear once");
    assert!(
        !subtree.contains("4 tool calls") && !subtree.contains("Read 2 files") && !subtree.contains(REPLY),
        "only the source records: {subtree:?}"
    );
    assert_eq!(copy(&mut app, "down y"), REPLY, "closed work has no hidden cursor stops");

    assert_eq!(copy(&mut app, "up right y"), work, "expand without descending");
    let exploration = copy(&mut app, "right y");
    assert!(
        exploration.starts_with("Read 2 files and ran 1 search"),
        "the first child summarizes the adjacent reads and search: {exploration:?}"
    );
    assert_eq!(copy(&mut app, "right right left y"), exploration, "enter exploration, then go back to its row");
    app.press("left");
    let selection = format!("{exploration}\n\n{command}");
    assert_eq!(copy(&mut app, "shift-down y"), selection, "the range takes the summary and the command");
    assert_eq!(copy(&mut app, "shift-up y"), exploration, "reversing direction shrinks the range");

    app.press("shift-down space up up z");
    assert_eq!(copy(&mut app, "y"), selection, "marks survive folding their ancestor");
    assert_eq!(copy(&mut app, "shift-y"), subtree, "subtree copy ignores marks");
    assert_eq!(copy(&mut app, "down shift-y"), REPLY, "folding work hides its descendants again");
    app.press("enter");
    let quoted = format!("> {exploration}\n\n> $ echo outline-check-passed\n> outline-check-passed\n\n");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), quoted));
}

#[gpui::test]
fn presented_snapshots_open_inline_and_quick_look_uses_the_original(cx: &mut TestAppContext) {
    const REPLY: &str = "The build results are ready.";
    const WIDTH: u32 = mu_base::present::THUMB_EDGE + 160;
    const HEIGHT: u32 = 480;
    let say: Say = Arc::new(|body| {
        if is_title_request(body) {
            return text_reply("Build results");
        }
        match body.matches("\"type\":\"tool_result\"").count() {
            0 => tool_reply("trend", "chart", &json!({"title":"Build trend", "kind":"spark", "values":[3,1,2]})),
            1 => tool_reply(
                "show",
                "present",
                &json!({"items":[
                    {"title":"Build screen", "path":"screen.png", "caption":"No errors"},
                    {"title":"Results", "path":"report.md", "caption":"Nightly timings"}
                ]}),
            ),
            _ => text_reply(REPLY),
        }
    });
    let env = Env::new("[permissions]\nmode = \"yolo\"\n", say);
    std::fs::write(env.work.join("screen.png"), png_of(WIDTH, HEIGHT)).unwrap();
    std::fs::write(env.work.join("trend.png"), png_of(480, 360)).unwrap();
    std::fs::write(
        env.work.join("report.md"),
        "# Nightly report\n\n![Build time](trend.png)\n\nThe full report ends here.\n",
    )
    .unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Show the build results.");
    app.wait_for("the completed reply and both kinds of presentation", |app| {
        app.vcx.read_entity(&view, |v, _| !v.agent().busy() && v.transcript_text().contains(REPLY))
            && app.bounds("present-chart").is_some()
            && app.bounds("present-image").is_some()
            && app.bounds("present-report-opening").is_some()
            && app.bounds("present-illustration").is_some()
    });
    assert!(app.bounds("present-report-reader").is_none());

    std::fs::remove_file(env.work.join("screen.png")).unwrap();
    app.click("present-image");
    app.wait_for("original in Quick Look after deleting the source", |app| app.bounds("quicklook-image").is_some());
    app.press("1");
    let scale = app.vcx.update(|w, _| w.scale_factor());
    let actual = gpui::size(px(WIDTH as f32 / scale), px(HEIGHT as f32 / scale));
    app.wait_for("actual size is the original, not the thumbnail", |app| {
        app.bounds("quicklook-image").is_some_and(|b| b.size == actual)
    });
    app.press("escape");
    app.wait_for("closing Quick Look", |app| app.bounds("quicklook").is_none());
    app.click("present-report-toggle");
    app.wait_for("text after the opening illustration in the whole report reader", |app| {
        app.bounds("present-report-reader").is_some() && app.bounds("present-report-part-2").is_some()
    });
    app.click("present-report-toggle");
    app.wait_for("the opening excerpt again", |app| {
        app.bounds("present-report-opening").is_some() && app.bounds("present-report-reader").is_none()
    });
}

#[gpui::test]
fn a_pasted_bang_reaches_the_model_but_a_typed_bang_runs_bash(cx: &mut TestAppContext) {
    let say: Say = Arc::new(|body| {
        if is_title_request(body) {
            text_reply("Paste check")
        } else if body.contains("!printf paste-bang") && body.contains("pasted-last-line") {
            text_reply("I received the pasted command as text.")
        } else {
            text_reply("Ready for a paste.")
        }
    });
    let env = Env::new("", say);
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Get ready");
    wait_for_reply(&mut app, &view, "the first turn", "Ready for a paste.");

    let paste = format!("!printf paste-bang > paste-bang-ran\n{}# pasted-last-line", "# comment\n".repeat(12));
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string(paste));
    app.press("cmd-v");
    app.wait_for("the paste marker", |app| {
        app.vcx.read_entity(&view, |v, cx| v.composer_text(cx).starts_with("[Paste #"))
    });
    app.press("enter");
    wait_for_reply(&mut app, &view, "the pasted bang as a prompt", "I received the pasted command as text.");
    assert!(!env.work.join("paste-bang-ran").exists());

    send(&mut app, "!printf typed-bang > typed-bang-ran");
    app.wait_for("the typed bash command to write its file", |_| {
        std::fs::read_to_string(env.work.join("typed-bang-ran")).is_ok_and(|s| s == "typed-bang")
    });
}

#[gpui::test]
fn a_large_paste_spills_privately_on_the_host_only_when_sent(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::sync::Mutex;

    fn files(dir: &Path) -> Vec<PathBuf> {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => panic!("read {}: {e}", dir.display()),
        };
        let mut files_here = Vec::new();
        for entry in entries {
            let entry = entry.unwrap();
            let ty = entry.file_type().unwrap();
            if ty.is_dir() {
                files_here.extend(files(&entry.path()));
            } else if ty.is_file() {
                files_here.push(entry.path());
            }
        }
        files_here.sort_unstable();
        files_here
    }

    let prompt = Arc::new(Mutex::new(String::new()));
    let received = prompt.clone();
    let say: Say = Arc::new(move |body| {
        if is_title_request(body) {
            text_reply("Review a paste")
        } else if body.contains("Analyze this pasted log:") {
            *received.lock().unwrap() = body.to_owned();
            text_reply("I received the prompt for the pasted log.")
        } else {
            text_reply("Ready for a paste.")
        }
    });
    let _env = Env::new("[paste]\nauto_file_threshold = 12\n", say);
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Get ready");
    wait_for_reply(&mut app, &view, "the first turn", "Ready for a paste.");
    let root = app.vcx.read_entity(&view, |v, _| PathBuf::from(v.agent().status.local_dir.as_ref().unwrap()));
    let before = files(&root);

    let data = (1..=24).map(|n| format!("fixture-paste-log-line {n}")).collect::<Vec<_>>().join("\n");
    app.type_text("Analyze this pasted log: ");
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string(data.clone()));
    app.press("cmd-v");
    app.wait_for("the unsent paste marker", |app| {
        app.vcx.read_entity(&view, |v, cx| v.composer_text(cx).starts_with("Analyze this pasted log: [Paste #"))
    });
    assert_eq!(files(&root), before, "pasting alone must not write a file on the host");
    assert!(prompt.lock().unwrap().is_empty());
    app.press("enter");
    wait_for_reply(&mut app, &view, "the host-backed paste prompt", "I received the prompt for the pasted log.");

    let paste = files(&root)
        .into_iter()
        .find(|f| !before.contains(f) && std::fs::read_to_string(f).is_ok_and(|contents| contents == data))
        .expect("the host stored the exact paste");
    assert_eq!(std::fs::metadata(&paste).unwrap().permissions().mode() & 0o777, 0o600);
    let prompt = prompt.lock().unwrap();
    assert!(prompt.contains(paste.file_name().unwrap().to_str().unwrap()), "the model sees the private file name");
    assert!(!prompt.contains("fixture-paste-log-line"), "the model does not see the paste inline");
}

#[gpui::test]
fn a_reply_file_reference_reads_from_the_original_host_directory_after_cd(cx: &mut TestAppContext) {
    let say: Say = Arc::new(|body| {
        text_reply(if is_title_request(body) { "Locate source" } else { "Check `src/missing.rs:27` for the summary." })
    });
    let env = Env::new("", say);
    std::fs::create_dir(env.work.path().join("other")).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "Where is the summary?");
    app.wait_for("the file position in the reply", |app| {
        app.vcx.read_entity(&view, |v, _| !v.running()) && app.bounds("markdown-file-reference").is_some()
    });
    let path = app.vcx.read_entity(&view, |v, _| v.cwd().join("src/missing.rs"));
    send(&mut app, "/cd other");
    app.wait_for("the agent to change its working directory", |app| {
        app.vcx.read_entity(&view, |v, _| v.cwd().ends_with("other")) && app.bounds("markdown-file-reference").is_some()
    });
    app.click("markdown-file-reference");
    app.wait_for("the host reports the missing file by full path", |app| {
        app.vcx.read_entity(&view, |v, _| {
            v.agent().entries().iter().any(|entry| {
                matches!(&entry.block, mu_front::block::Block::Error { text } if text.contains(path.to_str().unwrap()))
            })
        })
    });
}

#[gpui::test]
fn a_pasted_picture_is_sent_shown_as_a_thumbnail_and_opens_like_quick_look(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    let png = gpui::Image::from_bytes(gpui::ImageFormat::Png, picture_png());
    app.vcx.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image(png)] });
    app.press("cmd-v");
    app.wait_for("the picture in the composer", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 1));
    app.wait_for("its tile", |app| app.bounds("attachment-0").is_some());
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "", "the text holds no marker"));
    send(&mut app, "look");
    app.wait_for("the picture to go with the message", |app| {
        app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 0)
    });
    assert!(app.bounds("attachment-0").is_none(), "sending empties the strip");
    // The prompt's local entry is replaced by the agent's own as it starts: the picture is opened once it has.
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    app.wait_for("the thumbnail", |app| app.bounds("thumbnail").is_some());
    app.click("thumbnail");
    app.wait_for("the panel", |app| app.bounds("quicklook").is_some());
    app.click("quicklook-close");
    app.wait_for("the close button to close the panel", |app| app.bounds("quicklook").is_none());
    app.click("thumbnail");
    app.wait_for("the panel again", |app| app.bounds("quicklook").is_some());
    app.press("escape");
    app.wait_for("Esc to close it too", |app| app.bounds("quicklook").is_none());
}

#[gpui::test]
fn an_image_attached_by_path_opens_in_full_window_quick_look(cx: &mut TestAppContext) {
    let env = env();
    std::fs::write(env.work.path().join("pic.png"), picture_png()).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "/image pic.png");
    app.wait_for("the picture in the composer", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 1));
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "", "the text holds no marker"));
    app.wait_for("its tile", |app| app.bounds("attachment-0").is_some());

    app.click("attachment-0");
    app.wait_for("the fitted picture in Quick Look", |app| app.bounds("quicklook-image").is_some());
    let (viewport, scale) = app.vcx.update(|w, _| (w.viewport_size(), w.scale_factor()));
    let modal = app.bounds("quicklook").unwrap();
    assert_eq!(modal.origin, gpui::point(px(0.), px(0.)));
    assert_eq!(modal.size, viewport, "Quick Look covers the window, not just the tile");

    let picture = |app: &mut App| app.bounds("quicklook-image").expect("the picture is drawn");
    let fit = picture(&mut app);
    let actual = gpui::size(px(PICTURE_WIDTH as f32 / scale), px(PICTURE_HEIGHT as f32 / scale));
    assert!(fit.size.width < actual.width, "the large picture opens at Fit, not Actual Size");
    assert!(fit.origin.x >= px(0.) && fit.origin.x + fit.size.width <= viewport.width + px(1.));
    assert!(fit.origin.y > px(0.) && fit.origin.y + fit.size.height <= viewport.height + px(1.));
    for selector in ["quicklook-close", "quicklook-in", "quicklook-out", "quicklook-fit", "quicklook-actual"] {
        let control = app.bounds(selector).expect("Quick Look has header controls");
        assert!(control.origin.y + control.size.height <= fit.origin.y, "{selector} is above the image");
    }
    let is_actual = |app: &mut App| {
        let size = picture(app).size;
        f32::from(size.width - actual.width).abs() < 1. && f32::from(size.height - actual.height).abs() < 1.
    };

    app.click("quicklook-in");
    app.wait_for("the Zoom In button to enlarge the picture", |app| picture(app).size.width > fit.size.width);
    let zoomed = picture(&mut app);
    app.click("quicklook-out");
    app.wait_for("the Zoom Out button to shrink the picture", |app| picture(app).size.width < zoomed.size.width);
    app.click("quicklook-actual");
    app.wait_for("the Actual Size button to show one screen pixel per image pixel", is_actual);
    app.click("quicklook-fit");
    app.wait_for("the Fit button to restore the fitted bounds", |app| picture(app) == fit);

    app.press("+");
    app.wait_for("+ to enlarge the picture", |app| picture(app).size.width > fit.size.width);
    let zoomed = picture(&mut app);
    app.press("-");
    app.wait_for("- to shrink the picture", |app| picture(app).size.width < zoomed.size.width);
    app.press("1");
    app.wait_for("1 to show the actual size", is_actual);

    let before_scroll = picture(&mut app);
    app.vcx.simulate_event(gpui::ScrollEvent {
        position: before_scroll.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(150.))),
        ..Default::default()
    });
    app.wait_for("scrolling up to zoom in", |app| picture(app).size.width > before_scroll.size.width);
    let before_drag = picture(&mut app);
    let from = before_drag.center();
    app.drag(from, from + gpui::point(px(0.), px(32.)));
    app.wait_for("dragging to pan the zoomed picture", |app| picture(app).origin.y > before_drag.origin.y);
    assert_eq!(picture(&mut app).size, before_drag.size, "panning does not zoom");

    app.press("0");
    app.wait_for("0 to restore the fitted bounds after panning", |app| picture(app) == fit);
    app.press("escape");
    app.wait_for("Esc to close Quick Look", |app| app.bounds("quicklook").is_none());

    // the × shows while the pointer is over the tile, and takes the picture off
    let at = app.bounds("attachment-0").unwrap().center();
    app.vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    app.wait_for("the remove button", |app| app.bounds("attachment-remove-0").is_some());
    app.click("attachment-remove-0");
    app.wait_for("the picture to be removed", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 0));
    assert!(app.bounds("attachment-0").is_none());

    // Backspace in an empty field takes the last picture back
    send(&mut app, "/image pic.png");
    app.wait_for("the picture again", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 1));
    app.press("backspace");
    app.wait_for("Backspace to remove it", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 0));
}

#[gpui::test]
fn a_small_image_fits_to_the_window_in_quick_look(cx: &mut TestAppContext) {
    const W: u32 = 200;
    const H: u32 = 100;
    let env = env();
    std::fs::write(env.work.path().join("small.png"), png_of(W, H)).unwrap();
    let mut app = App::launch(cx);
    send(&mut app, "/image small.png");
    app.wait_for("the small picture tile", |app| app.bounds("attachment-0").is_some());

    app.click("attachment-0");
    app.wait_for("the fitted picture in Quick Look", |app| app.bounds("quicklook-image").is_some());
    let (viewport, scale) = app.vcx.update(|w, _| (w.viewport_size(), w.scale_factor()));
    let picture = |app: &mut App| app.bounds("quicklook-image").expect("the picture is drawn");
    let fit = picture(&mut app);
    let actual = gpui::size(px(W as f32 / scale), px(H as f32 / scale));
    let bar_btn = app.bounds("quicklook-fit").expect("Fit button");
    let canvas_h = viewport.height - (bar_btn.top() + bar_btn.bottom());

    assert!(fit.size.width > actual.width, "Fit scales a small picture up to the window, not capped at 100%");
    let fills_w = f32::from(viewport.width - fit.size.width).abs() < 1.;
    let fills_h = f32::from(canvas_h - fit.size.height).abs() < 1.;
    assert!(
        fills_w || fills_h,
        "Fit fills the canvas width or height (got {:?} in {:?}x{:?})",
        fit.size,
        viewport.width,
        canvas_h
    );

    let is_actual = |app: &mut App| {
        let size = picture(app).size;
        f32::from(size.width - actual.width).abs() < 1. && f32::from(size.height - actual.height).abs() < 1.
    };
    app.click("quicklook-actual");
    app.wait_for("1:1 to show actual pixels", is_actual);
    app.click("quicklook-fit");
    app.wait_for("Fit to scale the small picture back up to the window", |app| picture(app) == fit);
    app.press("1");
    app.wait_for("1 to show actual pixels", is_actual);
    app.press("0");
    app.wait_for("0 to restore Fit", |app| picture(app) == fit);
}

#[gpui::test]
fn an_agents_web_search_call_opens_the_web_setup_and_is_answered_when_it_is_closed(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    let (reply, mut answer) = tokio::sync::oneshot::channel();
    view.update_in(&mut app.vcx, |v, window, cx| {
        let ev = mu_base::events::AgentEvent::WebSetup { reply };
        v.on_out(crate::bridge::SessionOut::Event(ev), window, cx);
    });
    app.wait_for("the web setup", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    app.press("escape");
    app.wait_for("the setup to close", |app| !app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    assert_eq!(answer.try_recv(), Ok(false), "closing the flow answers the call: no");
}

#[gpui::test]
fn the_review_view_lists_the_changed_files_and_unfolds_one(cx: &mut TestAppContext) {
    let env = env();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(env.work.path())
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    std::fs::write(env.work.path().join("a.txt"), "one\ntwo\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    std::fs::write(env.work.path().join("a.txt"), "one\nTWO\n").unwrap();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    view.update_in(&mut app.vcx, |_, _, cx| cx.emit(crate::session::SessionEvent::OpenView("review")));
    app.wait_for("the changed file", |app| app.bounds("review-file").is_some());
    app.click("review-file");
    app.wait_for("its diff", |app| app.bounds("review-file-open").is_some());
}

#[gpui::test]
fn open_block_in_tile_shows_a_commands_whole_output_beside_the_session(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("y enter");
    app.wait_for("the command's block", |app| app.bounds("block-bash").is_some());
    let at = app.bounds("block-bash").unwrap().center();
    let none = gpui::Modifiers::none();
    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the menu", |app| app.bounds("context-open").is_some());
    app.click("context-open");
    app.wait_for("the output tile", |app| app.bounds("tool-output").is_some());
}

#[gpui::test]
fn dragging_a_divider_resizes_its_split_and_stays_within_the_limits(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("ctrl-x 3");
    let before = app.bounds("split-divider").expect("a split draws its divider");
    let vertical = before.size.height > before.size.width;
    let at = |b: gpui::Bounds<Pixels>, by: f32| {
        let c = b.center();
        if vertical { gpui::point(c.x + px(by), c.y) } else { gpui::point(c.x, c.y + px(by)) }
    };
    let along = |b: gpui::Bounds<Pixels>| if vertical { f32::from(b.origin.x) } else { f32::from(b.origin.y) };
    app.drag(before.center(), at(before, 120.0));
    let after = app.bounds("split-divider").unwrap();
    let moved = along(after) - along(before);
    assert!((moved - 120.0).abs() < 2.0, "the divider follows the pointer: moved {moved}");
    app.drag(after.center(), at(after, -(along(after) - 5.0)));
    let far = app.bounds("split-divider").unwrap();
    assert!(
        along(far) > 20.0 && along(far) < along(before),
        "a split keeps both its tiles: {} {} {}",
        along(before),
        along(after),
        along(far)
    );
}

#[gpui::test]
fn dragging_the_left_sidebar_resizes_it_and_keeps_room_for_the_session(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("ctrl-x s");
    let handle = |app: &mut App| app.bounds("left-sidebar-divider").expect("the open sidebar has a resize handle");
    let width = |app: &mut App| app.bounds("left-sidebar").expect("the sidebar is open").size.width;
    let start = width(&mut app);
    let from = handle(&mut app).center();
    app.drag(from, gpui::point(from.x + px(100.0), from.y));
    let wider = width(&mut app);
    assert!((f32::from(wider - start) - 100.0).abs() < 2.0, "the sidebar follows the drag");

    let viewport = app.vcx.update(|window, _| window.viewport_size().width);
    let from = handle(&mut app).center();
    app.drag(from, gpui::point(viewport - px(2.0), from.y));
    let widest = width(&mut app);
    assert!(widest > wider && f32::from(widest) <= f32::from(viewport) / 2.0, "growing leaves room for the session");

    let at = handle(&mut app).center();
    app.drag(gpui::point(at.x + px(60.0), at.y), gpui::point(at.x + px(120.0), at.y));
    assert_eq!(width(&mut app), widest, "a drag started in the session does not resize the sidebar");

    let from = handle(&mut app).center();
    app.drag(from, gpui::point(px(2.0), from.y));
    let narrow = width(&mut app);
    assert!(narrow > px(100.0) && narrow < start, "shrinking leaves a usable sidebar");

    app.press("ctrl-x [");
    assert!(app.bounds("left-sidebar-divider").is_none(), "a hidden sidebar has no resize handle");
    app.press("ctrl-x [");
    assert_eq!(width(&mut app), narrow, "reopening the sidebar restores its width");
}

#[gpui::test]
fn dragging_the_right_sidebar_resizes_it_and_keeps_room_for_the_session(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("ctrl-x s");
    app.press("ctrl-x ctrl-s");
    let handle = |app: &mut App| app.bounds("right-sidebar-divider").expect("the open sidebar has a resize handle");
    let width = |app: &mut App| app.bounds("right-sidebar").expect("the sidebar is open").size.width;
    let left = app.bounds("left-sidebar").unwrap().size.width;
    let start = width(&mut app);
    let from = handle(&mut app).center();
    app.drag(from, gpui::point(from.x - px(40.0), from.y));
    let wider = width(&mut app);
    assert!((f32::from(wider - start) - 40.0).abs() < 2.0, "the sidebar follows the drag");

    let viewport = app.vcx.update(|window, _| window.viewport_size().width);
    let from = handle(&mut app).center();
    app.drag(from, gpui::point(px(2.0), from.y));
    let widest = width(&mut app);
    assert!(widest > wider && widest <= (viewport - left) / 2.0, "growing leaves room for the session");
    assert_eq!(app.bounds("left-sidebar").unwrap().size.width, left, "the other sidebar keeps its width");

    let at = handle(&mut app).center();
    app.drag(gpui::point(at.x - px(60.0), at.y), gpui::point(at.x - px(120.0), at.y));
    assert_eq!(width(&mut app), widest, "a drag started in the session does not resize the sidebar");

    let from = handle(&mut app).center();
    app.drag(from, gpui::point(viewport - px(2.0), from.y));
    let narrow = width(&mut app);
    assert!(narrow > px(100.0) && narrow < start, "shrinking leaves a usable sidebar");

    app.press("ctrl-x ]");
    assert!(app.bounds("right-sidebar-divider").is_none(), "a hidden sidebar has no resize handle");
    app.press("ctrl-x ]");
    assert_eq!(width(&mut app), narrow, "reopening the sidebar restores its width");
}

#[gpui::test]
fn width_keys_resize_only_the_focused_sidebar(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("ctrl-x s");
    let width = |app: &mut App, selector| app.bounds(selector).unwrap().size.width;
    for (selector, other, focus) in
        [("right-sidebar", "left-sidebar", "ctrl-x ctrl-s"), ("left-sidebar", "right-sidebar", "ctrl-x s")]
    {
        app.press(focus);
        let before = width(&mut app, selector);
        let other_width = width(&mut app, other);
        app.press("ctrl-x }");
        let wider = width(&mut app, selector);
        assert!(wider > before, "the focused {selector} widens");
        app.press("ctrl-x {");
        assert!(width(&mut app, selector) < wider, "the focused {selector} narrows");
        assert_eq!(width(&mut app, other), other_width, "the unfocused sidebar stays put");
    }
}

#[gpui::test]
fn an_agent_that_does_not_start_gives_the_message_back_and_says_why(cx: &mut TestAppContext) {
    let env = env();
    env.agents_fail_to_start("no agent for you");
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "first words");
    app.wait_for("the failure", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "connection"));
    app.vcx.read_entity(&view, |v, cx| {
        assert_eq!(v.composer_text(cx), "first words", "the message is back in the composer");
        assert!(!v.transcript_text().contains("first words"), "and no longer in the transcript");
        assert!(v.is_draft(), "the tile is still a draft");
        assert!(v.dock_line().contains("no agent for you"), "{}", v.dock_line());
    });
    assert!(env.agents().is_empty());
}

#[gpui::test]
fn a_setup_flow_opens_in_a_draft_through_the_host_process_and_leaves_no_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/login");
    app.wait_for("the sign-in panel", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    // the panel's screens are the host process's answers: its first screen shows once they come back
    app.wait_for("the host to answer", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_loaded()));
    app.press("escape");
    assert!(!app.shell.read_with(&app.vcx, |s, _| s.setup_open()), "Esc closes the panel");
    assert!(env.agents().is_empty(), "a flow on a draft starts no agent");
}

#[gpui::test]
fn context_lists_and_trusts_the_directory_an_import_was_refused_from(cx: &mut TestAppContext) {
    let env = env();
    let outside = mu_testutil::tmp();
    std::fs::write(outside.join("notes.md"), "imported notes\n").unwrap();
    let agent_dir = env.home.join(".omp/agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::write(agent_dir.join("AGENTS.md"), format!("@{}\n", outside.join("notes.md").display())).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    let said = |app: &mut App, text: &'static str| {
        app.wait_for(text, |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains(text)))
    };
    send(&mut app, "/context");
    said(&mut app, "no directories are trusted for @-imports");
    send(&mut app, "/context trust");
    said(&mut app, "context files may @-import from");
    let canon = std::fs::canonicalize(&outside).unwrap();
    let stored = std::fs::read_to_string(env.home.join("context/trusted.json")).unwrap();
    assert!(stored.contains(&canon.display().to_string()), "the directory is stored: {stored}");
    send(&mut app, "/context");
    said(&mut app, "context files may @-import from:");
    send(&mut app, &format!("/context untrust {}", outside.display()));
    said(&mut app, "no longer trusting");
    // Unlike import trust, a context limit requires a session agent.
    send(&mut app, "/context limit max");
    said(&mut app, "This tile has no agent yet");
    assert!(env.agents().is_empty(), "a command on a draft starts no agent");
}

/// The number of the prompt `q<n>` that begins the oldest turn a tile holds, and of the newest.
fn held_turns(app: &mut App, view: &Entity<SessionView>) -> (usize, usize, usize) {
    app.vcx.read_entity(view, |v, _| {
        let prompts: Vec<usize> = v
            .agent()
            .entries()
            .iter()
            .filter_map(|e| match &e.block {
                mu_front::block::Block::UserPrompt { text, .. } => text.trim_start_matches('q').parse().ok(),
                _ => None,
            })
            .collect();
        (prompts.first().copied().unwrap_or(0), prompts.last().copied().unwrap_or(0), v.agent().held_bytes())
    })
}

#[gpui::test]
fn a_long_session_shows_its_tail_and_pages_earlier_history_in_and_out_within_the_window(cx: &mut TestAppContext) {
    use mu_front::limits::{BROWSING_FACTOR, PAGE_BYTES, WINDOW_CAP_BYTES};
    let env = env();
    // 1,500 turns, 6,000 messages, 30 MB on disk
    let id = env.long_session(1500, 10);
    let mut app = App::launch(cx);
    app.shell.update_in(&mut app.vcx, |s, window, cx| s.show_agent(id.clone(), window, cx));
    let view = app
        .shell
        .read_with(&app.vcx, |s, cx| s.session_views().into_iter().find(|v| v.read(cx).agent_id() == Some(&id)))
        .expect("the tile of the agent");
    app.wait_for("the newest turn", |app| held_turns(app, &view).1 == 1500);
    let (oldest, newest, held) = held_turns(&mut app, &view);
    assert_eq!(newest, 1500);
    assert!(held < 2 * 1024 * 1024, "attaching to a 30 MB session holds {held} bytes");
    assert!(oldest > 1000, "attaching holds a tail of the turns, not all: from q{oldest}");
    assert!(app.vcx.read_entity(&view, |v, _| v.agent().earlier().is_some()), "the rest is on disk");

    // Each scroll measures more of the virtual list. Stop sending input while a page is in flight.
    let wheel = |app: &mut App, toward_end: bool| {
        let Some((position, extent)) = app.vcx.read_entity(&view, |v, _| v.history_scroll_target()) else { return };
        let dy = if toward_end { -extent } else { extent };
        app.vcx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), dy)),
            ..Default::default()
        });
    };
    // The last page that fits is smaller than a page, so the window is full once less than a page of room is left.
    let full = |app: &mut App| {
        app.vcx.read_entity(&view, |v, _| v.agent().held_bytes() + PAGE_BYTES >= WINDOW_CAP_BYTES * BROWSING_FACTOR)
    };
    let mut before = oldest;
    for _ in 0..200 {
        app.wait_for("an earlier page", |app| {
            if held_turns(app, &view).0 < before {
                return true;
            }
            wheel(app, false);
            false
        });
        before = held_turns(&mut app, &view).0;
        if full(&mut app) {
            break;
        }
    }
    assert!(full(&mut app), "reading back reached the browsing window");
    let (oldest_now, newest_now, held) = held_turns(&mut app, &view);
    assert!(oldest_now < oldest, "reading back brought earlier turns in: q{oldest_now} against q{oldest}");
    assert_eq!(newest_now, 1500, "the end is still held");
    assert!(held <= WINDOW_CAP_BYTES * BROWSING_FACTOR + 256 * 1024, "browsing holds {held} bytes");

    // back to the end: the window shrinks to its size again
    app.wait_for("the reader back at the end", |app| {
        if app.vcx.read_entity(&view, |v, _| !v.agent().browsing()) {
            return true;
        }
        wheel(app, true);
        false
    });
    app.wait_for("the window back to its size", |app| held_turns(app, &view).2 <= WINDOW_CAP_BYTES);
}

/// The tool results a tile holds, oldest first, and where each one's output is.
fn tool_bodies(app: &mut App, view: &Entity<SessionView>) -> Vec<Option<mu_front::agent_view::Body>> {
    app.vcx.read_entity(view, |v, _| {
        let agent = v.agent();
        agent
            .entries()
            .iter()
            .filter(|e| matches!(e.block, mu_front::block::Block::Result { .. }))
            .map(|e| agent.body(e.id).cloned())
            .collect()
    })
}

/// What the `n`th tool result a tile holds says (the command and its output).
fn result_text(app: &mut App, view: &Entity<SessionView>, n: usize) -> String {
    app.vcx.read_entity(view, |v, _| {
        let results = v.agent().entries().iter().filter(|e| matches!(e.block, mu_front::block::Block::Result { .. }));
        let e = results.clone().nth(n).expect("that result");
        crate::cursor::text_of(&e.block).unwrap_or_default()
    })
}

/// A last turn whose tool output outweighs the window keeps the turn before it: the output was not sent (it is read
/// again when a row is opened), so the window holds the conversation.
#[gpui::test]
fn a_heavy_last_turn_that_fits_on_screen_keeps_the_turn_before_it(cx: &mut TestAppContext) {
    use mu_front::agent_view::Body;
    use mu_front::limits::WINDOW_CAP_BYTES;
    let env = env();
    // q2: 40 calls with 32 KB results, 1.3 MB on disk, shown as one folded group of calls
    let id = env.stored_session(&[(0, 0, 1), (40, 32, 0)]);
    let mut app = App::launch(cx);
    app.shell.update_in(&mut app.vcx, |s, window, cx| s.show_agent(id.clone(), window, cx));
    let view = app
        .shell
        .read_with(&app.vcx, |s, cx| s.session_views().into_iter().find(|v| v.read(cx).agent_id() == Some(&id)))
        .expect("the tile of the agent");
    app.wait_for("the last turn", |app| held_turns(app, &view).1 == 2);
    app.wait_for("the first turn", |app| held_turns(app, &view).0 == 1);
    app.wait_for("all 40 results", |app| tool_bodies(app, &view).len() == 40);
    app.drain();
    let (first, _, held) = held_turns(&mut app, &view);
    assert_eq!(first, 1, "the first turn stays");
    let bodies = tool_bodies(&mut app, &view);
    assert_eq!(bodies.len(), 40, "every result of the last turn is held");
    assert!(bodies.iter().all(|b| *b == Some(Body::Stub)), "as a stub: {bodies:?}");
    assert!(held < WINDOW_CAP_BYTES / 8, "the window holds the conversation, not 1.3 MB of output: {held}");
}

/// A row whose output came as a stub holds none of it; opening the row reads it from the session file.
#[gpui::test]
fn opening_a_tool_row_whose_output_is_a_stub_reads_the_output_again(cx: &mut TestAppContext) {
    use mu_front::agent_view::Body;
    let env = env();
    // q2: one call with a 32 KB result
    let id = env.stored_session(&[(0, 0, 1), (1, 32, 0)]);
    let mut app = App::launch(cx);
    app.shell.update_in(&mut app.vcx, |s, window, cx| s.show_agent(id.clone(), window, cx));
    let view = app
        .shell
        .read_with(&app.vcx, |s, cx| s.session_views().into_iter().find(|v| v.read(cx).agent_id() == Some(&id)))
        .expect("the tile of the agent");
    app.wait_for("the call's result", |app| !tool_bodies(app, &view).is_empty());
    assert_eq!(tool_bodies(&mut app, &view), [Some(Body::Stub)], "at first sight");
    app.wait_for("the call's row", |app| app.bounds("bash-title").is_some());
    assert_eq!(tool_bodies(&mut app, &view), [Some(Body::Stub)], "when it is drawn");
    assert!(!result_text(&mut app, &view, 0).contains("xxxx"), "the output is not held");

    app.click("outline-expand");
    app.wait_for("the output", |app| result_text(app, &view, 0).contains("xxxx"));
    assert_eq!(tool_bodies(&mut app, &view), [Some(Body::Held)]);
    assert!(result_text(&mut app, &view, 0).contains(&"x".repeat(32 * 1024)), "all of it, not a part");
}

/// The window takes the output of the oldest results of a live turn back to stubs, and opening one of them shows the
/// output again.
#[gpui::test]
fn opening_a_live_tool_row_the_window_stubbed_shows_its_output_again(cx: &mut TestAppContext) {
    use mu_front::agent_view::Body;
    const CALLS: usize = 8;
    let say: Say = Arc::new(|body| {
        if is_title_request(body) {
            return text_reply("Output");
        }
        match body.matches("\"type\":\"tool_result\"").count() {
            n if n < CALLS => tool_reply(
                &format!("c{n}"),
                "bash",
                &json!({"command": format!("echo call-{n}; head -c 20000 /dev/zero | tr '\\0' x")}),
            ),
            _ => text_reply("All the output is in."),
        }
    });
    let _env = Env::new("[permissions]\nmode = \"yolo\"\n", say);
    let mut app = App::launch(cx);
    let view = app.session();
    // 8 results of 20 KB do not fit in 64 KB
    view.update(&mut app.vcx, |v, _| v.set_window_cap(64 * 1024));
    send(&mut app, "Print it all.");
    wait_for_reply(&mut app, &view, "the reply", "All the output is in.");
    app.drain();

    let bodies = tool_bodies(&mut app, &view);
    assert_eq!(bodies.len(), CALLS);
    assert_eq!(bodies[0], Some(Body::Stub), "the oldest result was taken back to its stub: {bodies:?}");
    assert_eq!(bodies[CALLS - 1], Some(Body::Held), "the newest keeps its output: {bodies:?}");
    assert!(!result_text(&mut app, &view, 0).contains("xxxx"));
    app.vcx.read_entity(&view, |v, _| assert!(v.agent().held_bytes() <= 64 * 1024, "{}", v.agent().held_bytes()));

    // Browse Transcript: the reply, the group of calls, its first row (the oldest call), and open it
    app.press("ctrl-shift-r end up right right right");
    app.wait_for("the oldest result's output", |app| tool_bodies(app, &view)[0] == Some(Body::Held));
    // the same text as a result the window never took back, the one the model was given
    let newest = result_text(&mut app, &view, CALLS - 1);
    assert!(newest.contains("xxxx"), "{newest}");
    let last = format!("call-{}", CALLS - 1);
    assert_eq!(result_text(&mut app, &view, 0).replace("call-0", &last), newest);
}

#[gpui::test]
fn a_follower_attaches_to_an_agent_only_while_it_waits_or_runs(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    // an agent the app did not start a tile for, in ask mode so that its call waits for an answer
    let start = launch::AgentStart {
        model: Some("anthropic/claude-sonnet-5-5".into()),
        thinking: None,
        permissions: Some("ask".into()),
    };
    let id = env.start_agent(&start);
    let list = list_of_all(&mut app);
    app.wait_for("the agent in the list", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    // idle: the app holds no connection to it, however often it is polled
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    app.drain();
    let polled = hub.read_with(&app.vcx, |h, _| h.polls);
    for _ in 0..3 {
        hub.update(&mut app.vcx, |h, cx| h.poll(cx));
        app.drain();
    }
    assert!(hub.read_with(&app.vcx, |h, _| h.polls) >= polled + 3, "the polls ran");
    let followers = |app: &mut App| app.shell.read_with(&app.vcx, |s, cx| s.followers(&id, cx));
    assert_eq!(followers(&mut app).0, 0, "an idle agent has no follower");
    assert!(env.agents()[0].clients.is_empty(), "and no client: {:?}", env.agents()[0].clients);

    // a message wakes it, its call asks, and the follower sees the request
    let said = std::process::Command::new(&env.mu).args(["notify", &id, "run it"]).output().expect("mu notify");
    assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
    app.wait_for("the request to be seen", |app| {
        let (n, status) = followers(app);
        n == 1 && status.is_some_and(|s| s.waiting.is_some())
    });
    let row = &env.agents()[0];
    assert!(row.running && row.clients.iter().any(|c| c.observer), "the follower is an observer: {row:?}");
}

/// Another connection joins the agent as a controller beside the app's tile; the tile stays a controller, and a
/// command it sends (not only a message) goes out with no question.
#[gpui::test]
fn a_tile_stays_a_controller_when_another_connection_joins(cx: &mut TestAppContext) {
    use mu_base::wire::{ClientLine, History, MIN_WIRE, Role, WIRE, to_line};
    use std::process::Stdio;
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "hi");
    wait_for_reply(&mut app, &view, "the reply", "hello from the fake");
    let id = env.agents()[0].id.clone();

    // the other connection joins as a controller and holds its connection while its stdin stays open
    let mut other = std::process::Command::new(&env.mu)
        .args(["attach", "--stdio", &id])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("mu attach");
    let hello = ClientLine::Hello {
        wire: WIRE,
        min_wire: Some(MIN_WIRE),
        version: "test".into(),
        reconnect: false,
        host: "other".into(),
        client: "other-client".into(),
        take: false,
        role: Role::Control,
        attend: true,
        host_only: false,
        history: History::None,
        snapshot: false,
        history_checkpoint: None,
        deferred_tools: false,
        codec: None,
    };
    let line = to_line(&hello) + "\n";
    other.stdin.as_mut().expect("its stdin").write_all(line.as_bytes()).expect("the hello");
    app.wait_for("both connections to be listed", |_| env.agents()[0].clients.len() == 2);
    assert!(!app.vcx.read_entity(&view, |v, _| v.is_observing()), "the tile was not demoted");

    // `/rename` goes out at once: no question about control
    send(&mut app, "/rename shared");
    app.wait_for("the rename", |_| env.agents()[0].title.as_deref() == Some("shared"));
    assert_ne!(app.vcx.read_entity(&view, |v, _| v.dock_name()), "ask");
    assert!(!app.vcx.read_entity(&view, |v, _| v.is_observing()));
    let _ = other.kill();
    let _ = other.wait();
}

#[gpui::test]
fn a_click_on_an_agent_row_opens_that_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    // an agent the app has no tile for
    let id = env.start_agent(&launch::AgentStart::default());
    click_only_agent(&mut app, &id);
    app.wait_for("a tile to show the agent", |app| {
        let views = app.shell.read_with(&app.vcx, |s, _| s.session_views());
        views.iter().any(|v| app.vcx.read_entity(v, |v, _| v.agent_id() == Some(id.as_str())))
    });
}

/// The window closes as it does when the app quits: what it holds stays in `windows.json` for the next start.
fn close_as_quit(app: &mut App) {
    app.vcx.update(|_, cx| crate::windows::quitting(cx));
    app.window.update(&mut app.vcx, |_, window, _| window.remove_window()).expect("the window closes");
}

/// What `windows.json` holds.
fn open_windows(env: &Env) -> Option<crate::workspace::OpenWindows> {
    crate::guard::background(|| crate::workspace::OpenWindows::load(&env.home())).expect("windows.json reads")
}

/// The layout parked for `home`'s profile, as its file holds it.
fn parked(home: &mu_common::paths::Home) -> Option<crate::workspace::Workspace> {
    let text = std::fs::read_to_string(crate::workspace::path(home)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The agents the window shows a tile of.
fn shown_agents(app: &mut App) -> Vec<String> {
    let views = app.shell.read_with(&app.vcx, |s, _| s.session_views());
    views.iter().filter_map(|v| app.vcx.read_entity(v, |v, _| v.agent_id().map(str::to_string))).collect()
}

/// A window whose tabs are named `names` and show nothing saved, at the place `at` (x, y, w, h).
fn saved_window(profile: Option<&str>, names: &[&str], at: (f32, f32, f32, f32)) -> crate::workspace::SavedWindow {
    use crate::workspace::{Mode, SavedTab, WindowState, Workspace};
    let tabs = names
        .iter()
        .map(|n| SavedTab { name: Some(n.to_string()), root: None, left: None, right: None, focus: None, zoom: None })
        .collect();
    crate::workspace::SavedWindow {
        profile: profile.map(str::to_string),
        workspace: Workspace {
            window: Some(WindowState { mode: Mode::Windowed, x: at.0, y: at.1, w: at.2, h: at.3 }),
            tabs,
            ..Workspace::default()
        },
    }
}

fn remote_env() -> Env {
    Env::with_remote("[permissions]\nmode = \"ask\"\n", model())
}

/// Puts the first tile's draft on the remote `host`, in `dir`, the way a person does: the host button, the host's
/// row, the folder button, "Other Folder…", the path pasted, Return. It waits for a poll to find the remote first.
fn draft_on(app: &mut App, host: &str, dir: &std::path::Path) {
    use crate::views::session::row_id;
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == host))
    });
    let view = app.session();
    app.click("place-host");
    let rows = app.vcx.read_entity(&view, |v, _| v.place_rows());
    let at = rows.iter().position(|r| r == host).unwrap_or_else(|| panic!("no row for {host} in {rows:?}"));
    app.wait_for("the host pop-up", |app| app.bounds(row_id(at)).is_some());
    app.click(row_id(at));
    choose_draft_folder(app, &view, dir);
    let want = (crate::places::DraftHost::Remote(host.to_string()), dir.to_path_buf());
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.draft_place()), Some(want), "the draft is where it was sent");
}

fn choose_draft_folder(app: &mut App, view: &Entity<SessionView>, dir: &std::path::Path) {
    use crate::views::session::row_id;
    app.click("place-folder");
    let last = app.vcx.read_entity(view, |v, _| v.place_rows()).len() - 1;
    app.wait_for("the folder pop-up", |app| app.bounds(row_id(last)).is_some());
    app.click(row_id(last));
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string(dir.display().to_string()));
    app.press("ctrl-v");
    app.press("enter");
}

#[gpui::test]
fn project_picker_remembers_a_confirmed_local_folder_in_a_new_draft(cx: &mut TestAppContext) {
    use crate::places::DraftHost;
    use crate::views::session::row_id;

    let env = env();
    let dir = env.work.path().join("local-project");
    std::fs::create_dir(&dir).unwrap();
    let mut app = App::launch(cx);
    let first = app.session();
    choose_draft_folder(&mut app, &first, &dir);
    assert_eq!(app.vcx.read_entity(&first, |v, _| v.draft_place()), Some((DraftHost::Local, dir.clone())));

    app.press("cmd-t");
    let next = app.newest_session();
    app.click("place-folder");
    let rows = app.vcx.read_entity(&next, |v, _| v.place_rows());
    let at = rows.iter().position(|row| row == "local-project").unwrap_or_else(|| panic!("folder lost: {rows:?}"));
    app.wait_for("the local project row", |app| app.bounds(row_id(at)).is_some());
    app.click(row_id(at));
    assert_eq!(app.vcx.read_entity(&next, |v, _| v.draft_place()), Some((DraftHost::Local, dir)));

    app.drain();
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub().downgrade());
    close_as_quit(&mut app);
    drop((app, first, next));
    cx.update(crate::windows::started);
    cx.run_until_parked();
    assert!(hub.upgrade().is_none(), "the relaunched app must read the history from disk");
    let mut app = App::launch(cx);
    app.press("cmd-t");
    let view = app.newest_session();
    app.click("place-folder");
    app.wait_for("the local folder after restart", |app| {
        app.vcx.read_entity(&view, |v, _| v.place_rows().iter().any(|row| row == "local-project"))
    });
}

#[gpui::test]
fn project_picker_remembers_confirmed_remote_folders_in_a_new_draft(cx: &mut TestAppContext) {
    use crate::places::DraftHost;
    use crate::views::session::row_id;

    let env = remote_env();
    let dir = env.work.path().join("remote-project");
    let other = env.work.path().join("another-remote-project");
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(&other).unwrap();
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", &dir);
    send(&mut app, &format!("/remote new here {}", other.display()));
    let explicit = app.newest_session();
    let host = DraftHost::Remote("here".into());
    assert_eq!(app.vcx.read_entity(&explicit, |v, _| v.draft_place()), Some((host.clone(), other)));

    app.press("cmd-t");
    let next = app.newest_session();
    app.click("place-folder");
    let rows = app.vcx.read_entity(&next, |v, _| v.place_rows());
    assert!(rows.iter().any(|row| row == "another-remote-project"), "folder lost: {rows:?}");
    let at = rows.iter().position(|row| row == "remote-project").unwrap_or_else(|| panic!("folder lost: {rows:?}"));
    app.wait_for("the remote project row", |app| app.bounds(row_id(at)).is_some());
    app.click(row_id(at));
    assert_eq!(app.vcx.read_entity(&next, |v, _| v.draft_place()), Some((host, dir)));
}

#[gpui::test]
fn project_picker_remembers_a_remote_folder_after_its_agent_leaves_the_listing(cx: &mut TestAppContext) {
    use crate::views::session::row_id;

    let env = env();
    let listing = env.home.join("project-listing");
    let remote = json!({"remote": "here", "new": ["/bin/false"]});
    let agent = json!({"id": "previous", "cwd": "/work/previous-project", "started": 1,
                       "host": "here", "attach": ["/bin/false"]});
    let sources = json!([["/bin/cat", listing]]);
    std::fs::write(env.home.join("config.toml"), format!("[sessions]\nsources = {sources}\n")).unwrap();
    std::fs::write(&listing, format!("{remote}\n{agent}\n")).unwrap();
    let mut app = App::launch(cx);
    app.wait_for("the remote agent to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| !s.remote_agent_ids().is_empty())
    });

    std::fs::write(&listing, format!("{remote}\n")).unwrap();
    app.refresh_sources("the remote agent to leave the listing", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_agent_ids().is_empty() && s.remote_targets() == ["here"])
    });
    let view = app.session();
    app.click("place-host");
    app.wait_for("the remote host row", |app| app.bounds(row_id(1)).is_some());
    app.click(row_id(1));
    app.click("place-folder");
    let rows = app.vcx.read_entity(&view, |v, _| v.place_rows());
    assert_eq!(rows, ["previous-project", "Other Folder…"]);
}

#[gpui::test]
fn a_local_draft_completes_and_confirms_a_folder_by_keyboard(cx: &mut TestAppContext) {
    use crate::places::DraftHost;
    use crate::views::session::row_id;
    use std::path::Path;

    let env = env();
    let dir = env.work.path().join("project-folder");
    std::fs::create_dir(&dir).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    app.click("place-folder");
    let last = app.vcx.read_entity(&view, |v, _| v.place_rows()).len() - 1;
    app.wait_for("the last row of the folder pop-up", |app| app.bounds(row_id(last)).is_some());
    app.click(row_id(last));
    app.wait_for("the inline folder picker", |app| app.vcx.read_entity(&view, |v, _| v.draft_typing().is_some()));

    // Start with no match so the candidate after Backspace cannot be from the initial listing.
    let unmatched = env.work.path().join("project-x");
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string(unmatched.display().to_string()));
    app.press("ctrl-v");
    app.wait_for("no candidates for the pasted path", |app| {
        app.bounds("folder-confirm").is_some() && app.bounds("dir-row-0").is_none()
    });
    app.press("backspace");
    app.wait_for("a live candidate for the absolute prefix", |app| app.bounds("dir-row-0").is_some());
    app.press("tab");
    app.vcx.read_entity(&view, |v, _| {
        assert_eq!(v.draft_typing().as_deref().map(Path::new), Some(dir.as_path()), "Tab completes the prefix");
    });
    app.press("enter");
    app.vcx.read_entity(&view, |v, _| {
        assert_eq!(v.draft_place(), Some((DraftHost::Local, dir)));
        assert!(v.draft_typing().is_none(), "Return closes the picker");
    });
}

#[gpui::test]
fn a_new_draft_preselects_the_last_host_picked(cx: &mut TestAppContext) {
    use crate::places::DraftHost;
    use crate::views::session::row_id;

    let _env = remote_env();
    let mut app = App::launch(cx);
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"))
    });
    let first = app.session();
    let host = |app: &App, view: &Entity<SessionView>| app.vcx.read_entity(view, |v, _| v.draft_place().unwrap().0);
    assert_eq!(host(&app, &first), DraftHost::Local);
    app.click("place-host");
    let rows = app.vcx.read_entity(&first, |v, _| v.place_rows());
    let here = rows.iter().position(|name| name == "here").unwrap();
    app.wait_for("the remote row", |app| app.bounds(row_id(here)).is_some());
    app.click(row_id(here));

    let remote = DraftHost::Remote("here".into());
    app.press("cmd-t");
    let next = app.newest_session();
    assert_eq!(host(&app, &next), remote);
    app.click("place-host");
    app.wait_for("the host picker", |app| app.bounds(row_id(1)).is_some());
    app.press("enter");
    assert_eq!(host(&app, &next), remote, "Return confirms the preselected remote");

    app.press("cmd-t");
    app.click("place-host");
    app.wait_for("the local row", |app| app.bounds(row_id(0)).is_some());
    app.click(row_id(0));
    app.press("cmd-t");
    let next = app.newest_session();
    assert_eq!(host(&app, &next), DraftHost::Local, "picking this machine replaces the remembered remote");
    assert_eq!(host(&app, &first), remote, "a later choice does not move an existing draft");
}

#[gpui::test]
fn a_new_draft_falls_back_to_this_machine_when_the_last_host_is_unlisted(cx: &mut TestAppContext) {
    use crate::places::DraftHost;
    use crate::views::session::row_id;

    let env = env();
    let listing = env.home.join("draft-host-listing");
    let remote = json!({"remote": "preferred", "new": ["/bin/false"]});
    let other = json!({"remote": "other", "new": ["/bin/false"]});
    let feeds = json!([["/bin/cat", listing]]);
    std::fs::write(env.home.join("config.toml"), format!("[sessions]\nsources = {feeds}\n")).unwrap();
    std::fs::write(&listing, format!("{other}\n{remote}\n")).unwrap();
    let mut app = App::launch(cx);
    app.wait_for("both hosts to be listed", |app| app.shell.read_with(&app.vcx, |s, _| s.remote_targets().len() == 2));
    app.click("place-host");
    app.wait_for("the preferred row", |app| app.bounds(row_id(2)).is_some());
    app.click(row_id(2));
    let first = app.session();
    let preferred = DraftHost::Remote("preferred".into());
    let host = |app: &App, view: &Entity<SessionView>| app.vcx.read_entity(view, |v, _| v.draft_place().unwrap().0);
    assert_eq!(host(&app, &first), preferred);

    std::fs::write(&listing, format!("{other}\n")).unwrap();
    app.refresh_sources("only the other remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets() == ["other"])
    });
    app.press("cmd-t");
    let next = app.newest_session();
    assert_eq!(
        app.vcx.read_entity(&next, |v, _| v.draft_place()),
        Some((DraftHost::Local, crate::launch::start_dir())),
        "an unavailable preference starts a local draft in the local folder, not on another remote"
    );

    std::fs::write(&listing, format!("{other}\n{remote}\n")).unwrap();
    app.refresh_sources("the preferred remote to return", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().len() == 2)
    });
    app.press("cmd-t");
    let next = app.newest_session();
    assert_eq!(host(&app, &next), preferred, "falling back did not forget the user's choice");
}

#[gpui::test]
fn a_new_draft_remembers_the_host_of_an_older_draft_that_started(cx: &mut TestAppContext) {
    use crate::places::DraftHost;
    use crate::views::session::row_id;

    let _env = remote_env();
    let mut app = App::launch(cx);
    let older = app.session();
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"))
    });
    app.press("cmd-t");
    app.click("place-host");
    app.wait_for("the remote row", |app| app.bounds(row_id(1)).is_some());
    app.click(row_id(1));
    app.press("cmd-w");

    send(&mut app, "hello");
    wait_for_reply(&mut app, &older, "the older local draft's reply", "hello from the fake");
    app.press("cmd-t");
    let next = app.newest_session();
    assert_eq!(
        app.vcx.read_entity(&next, |v, _| v.draft_place().unwrap().0),
        DraftHost::Local,
        "starting the older draft supersedes the remembered remote"
    );
}

#[gpui::test]
fn move_confirms_before_stopping_and_a_failed_move_leaves_the_source_resumable(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"))
    });
    send(&mut app, "/move here");
    assert!(!app.vcx.has_pending_prompt(), "a draft does not move");
    send(&mut app, "hello");
    app.wait_for("the idle session", |app| {
        app.vcx.read_entity(&view, |v, _| !v.running() && v.transcript_text().contains("hello from the fake"))
    });
    let original = env.agents().remove(0);
    send(&mut app, "/move local");
    assert!(!app.vcx.has_pending_prompt(), "the current host is not a destination");
    send(&mut app, "/move here");
    app.wait_for("the move confirmation", |app| app.vcx.has_pending_prompt());
    assert_eq!(env.agents()[0].id, original.id, "asking does not stop the source");
    app.vcx.simulate_prompt_answer("Cancel");
    app.vcx.run_until_parked();
    assert_eq!(env.agents()[0].id, original.id, "cancelling leaves the same agent running");

    // The test's working directory is not a Git checkout, so the confirmed move cannot complete.
    send(&mut app, "/move here");
    app.wait_for("the move confirmation again", |app| app.vcx.has_pending_prompt());
    app.vcx.simulate_prompt_answer("Move Session");
    app.wait_for("the move failure and resume instructions", |app| {
        app.vcx.read_entity(&view, |v, _| {
            v.phase() == crate::binding::Phase::Exited && v.transcript_text().contains("resume it on local")
        })
    });
    assert!(env.agents().is_empty(), "the confirmed move stopped the source");
    app.press("enter");
    app.wait_for("the original conversation to restart", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents()[0].id, original.id);
}

#[gpui::test]
fn move_accepts_a_named_source_and_local_destination(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    let view = app.session();
    send(&mut app, "hello");
    app.wait_for("the idle remote session", |app| {
        app.vcx.read_entity(&view, |v, _| {
            v.host_name() == "here" && !v.running() && v.transcript_text().contains("hello from the fake")
        })
    });
    send(&mut app, "/move local");
    app.wait_for("the move confirmation", |app| app.vcx.has_pending_prompt());
    app.vcx.simulate_prompt_answer("Cancel");
    app.vcx.run_until_parked();
    assert_eq!(env.agents().len(), 1);
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.host_name().to_owned()), "here");
}

/// A remote agent's request is answered from its tile, and the agent started where the draft said, not recorded as
/// one the app must stop.
#[gpui::test]
fn a_remote_agents_request_is_answered_from_its_tile(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    // ssh runs the start command after `cd` to the folder, so it must exist there.
    let dir = env.work.path().join("sub");
    std::fs::create_dir_all(&dir).unwrap();
    draft_on(&mut app, "here", &dir);
    let view = app.session();
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("y enter");
    app.wait_for("the result", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the terminal said it"))
    });
    assert!(dir.join("made-by-the-test").exists(), "the approved call ran in the agent's folder on the remote");
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.host_name().to_string()), "here", "the header names the remote");
    let agents = env.agents();
    assert_eq!(agents.len(), 1, "one agent runs: {agents:?}");
    assert_eq!(std::path::Path::new(&agents[0].cwd), dir, "the draft's folder reached the remote");
    assert!(env.started().ids().is_empty(), "an agent a remote started is not the app's to stop on quit");
}

#[gpui::test]
fn the_sidebar_keeps_remote_agents_when_the_host_disconnects(cx: &mut TestAppContext) {
    let env = remote_env();
    let offline = env.home.join("offline");
    let pid = env.home.join("watch-pid");

    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    send(&mut app, "hello");
    let view = app.session();
    app.wait_for("the remote reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;
    let key = format!("here/{id}");
    let list = list_of_all(&mut app);
    let shown = |app: &App| app.vcx.read_entity(&list, |l, _| l.agents_shown());
    let reachable = |app: &App| app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"));
    app.wait_for("a poll to list the remote agent in the sidebar", |app| {
        let listed = app.shell.read_with(&app.vcx, |s, cx| {
            s.hub().read(cx).roster().remote.iter().any(|r| crate::watch::row_key(r) == key)
        });
        listed && shown(app).contains(&key)
    });

    std::fs::write(&offline, "").unwrap();
    let watch = std::fs::read_to_string(pid).unwrap().trim().parse::<i32>().unwrap();
    // SAFETY: the fake ssh execs the listing stream in place.
    assert_eq!(unsafe { libc::kill(watch, libc::SIGKILL) }, 0);
    app.wait_for("the disconnected remote watch", |app| !reachable(app));
    let rows = shown(&app);
    assert!(rows.contains(&key), "a failed remote listing hid {key} from the sidebar: {rows:?}");

    view.update_in(&mut app.vcx, |_, _, cx| cx.emit(crate::session::SessionEvent::StopAgent));
    app.wait_for("the offline tile to close", |app| app.session().read_with(&app.vcx, |v, _| v.is_draft()));
    let name = ("here".to_string(), id);
    let pending = |app: &App| app.shell.read_with(&app.vcx, |s, cx| s.hub().read(cx).pending_stop(&name));
    assert!(pending(&app));
    assert_eq!(env.agents().len(), 1, "the remote is still unreachable");
    std::fs::remove_file(offline).unwrap();
    app.refresh_sources("the queued stop to complete on reconnect", |app| reachable(app) && !pending(app));
    assert!(env.agents().is_empty(), "the queued stop did not reach the remote");
    app.wait_for("a successful empty listing to clear the row", |app| reachable(app) && !shown(app).contains(&key));
}

#[gpui::test]
fn a_failed_source_keeps_only_its_own_sidebar_rows(cx: &mut TestAppContext) {
    let env = env();
    let failing = env.home.join("failing-list");
    let healthy = env.home.join("healthy-list");
    let command = |path: &std::path::Path| vec!["/bin/cat".to_string(), path.to_string_lossy().into_owned()];
    let sources = json!([command(&failing), command(&healthy)]);
    std::fs::write(env.home.join("config.toml"), format!("[sessions]\nsources = {sources}\n")).unwrap();
    let retained = json!({"host": "far", "id": "retained", "title": "Retained"});
    let fresh = json!({"host": "near", "id": "fresh", "title": "Fresh"});
    let cleared = json!({"host": "near", "id": "cleared", "title": "Cleared"});
    std::fs::write(&failing, format!("{retained}\n{fresh}\n")).unwrap();
    std::fs::write(&healthy, format!("{cleared}\n")).unwrap();

    let mut app = App::launch(cx);
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    let list = list_of_all(&mut app);
    let shown = |app: &App, key: &str| app.vcx.read_entity(&list, |l, _| l.agents_shown().iter().any(|r| r == key));
    let listed = |app: &App, key: &str| {
        app.vcx.read_entity(&hub, |h, _| h.roster().remote.iter().any(|r| crate::watch::row_key(r) == key))
    };
    app.wait_for("all three agents in the sidebar", |app| {
        ["far/retained", "near/fresh", "near/cleared"].into_iter().all(|key| shown(app, key))
    });

    let failed = json!({"remote": "far", "list_failed": true});
    let replacement = env.home.join("next-list");
    std::fs::write(&replacement, format!("{failed}\n{fresh}\n")).unwrap();
    std::fs::rename(&replacement, &failing).unwrap();
    app.refresh_sources("the host failure to leave its row unlisted", |app| {
        !listed(app, "far/retained") && shown(app, "far/retained")
    });

    // Nonzero exit exercises the same capture result as a timeout, without waiting for the deadline.
    std::fs::remove_file(&failing).unwrap();
    std::fs::write(&healthy, "").unwrap();
    app.refresh_sources("the failed command and the other command's empty listing", |app| {
        !listed(app, "near/fresh") && !shown(app, "near/cleared")
    });
    assert!(shown(&app, "far/retained"), "the source failure dropped an already retained row");
    assert!(shown(&app, "near/fresh"), "the source failure dropped a previously fresh row");

    std::fs::write(&failing, "").unwrap();
    app.refresh_sources("successful empty output to replace the failed source's history", |app| {
        !shown(app, "far/retained") && !shown(app, "near/fresh")
    });

    std::fs::write(&failing, format!("{fresh}\n")).unwrap();
    app.refresh_sources("the source's row to return", |app| listed(app, "near/fresh"));
    std::fs::remove_file(&failing).unwrap();
    app.refresh_sources("the row to be retained again", |app| !listed(app, "near/fresh") && shown(app, "near/fresh"));
    hub.update(&mut app.vcx, |h, cx| {
        h.configure(vec![command(&healthy)], Default::default(), cx);
        h.poll(cx);
    });
    app.wait_for("the removed source's row to disappear", |app| !shown(app, "near/fresh"));
}

/// `/remote` from a composer: `new` makes a draft on the remote, `notify` reaches the agent and `stop` ends it.
#[gpui::test]
fn the_remote_command_starts_notifies_and_stops_an_agent_on_a_remote(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"))
    });
    let dir = env.work.path().join("sub");
    std::fs::create_dir(&dir).unwrap();
    send(&mut app, &format!("/remote new here {}", dir.display()));
    let view = app.newest_session();
    app.wait_for("a draft on the remote", |app| {
        let want = (crate::places::DraftHost::Remote("here".into()), dir.clone());
        app.vcx.read_entity(&view, |v, _| v.draft_place()) == Some(want)
    });
    send(&mut app, "hello");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    app.wait_for("the agent's row", |app| app.shell.read_with(&app.vcx, |s, _| !s.remote_agent_ids().is_empty()));
    let id = app.shell.read_with(&app.vcx, |s, _| s.remote_agent_ids().remove(0));
    send(&mut app, &format!("/remote notify {id} look at this"));
    app.wait_for("the remote's answer", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("message to"))
    });
    send(&mut app, "/remote stop nothing-like-this");
    app.wait_for("the refusal", |app| {
        app.vcx
            .read_entity(&view, |v, _| v.transcript_text().contains("No agent on a remote matches nothing-like-this"))
    });
    assert_eq!(env.agents().len(), 1, "a stop that names no agent stops none");
    send(&mut app, &format!("/remote stop {id}"));
    assert!(!app.vcx.has_pending_prompt(), "stopping a remote agent asks no confirmation");
    app.wait_for("the agent to stop", |_| env.agents().is_empty());
    assert_eq!(app.shell.read_with(&app.vcx, |s, _| s.tab_count()), 1);
}

/// `/remote new` and switching a draft's host refresh the model picker from that host's `mu host --stdio`.
#[gpui::test]
fn remote_new_refreshes_the_model_picker(cx: &mut TestAppContext) {
    use crate::views::session::row_id;

    let far_home = mu_testutil::tmp();
    std::fs::write(far_home.path().join("models.toml"), "[models.\"remote/remote-only\"]\ncontext_window = 100000\n")
        .expect("remote models.toml");
    let mu_bin = mu_bin().display().to_string();
    let far_row = json!({
        "remote": "far",
        "new": ["true"],
        "host": [
            "env",
            format!("MU_TEST_HOME={}", far_home.path().display()),
            format!("MU_HOME={}", far_home.path().display()),
            format!("HOME={}", far_home.path().display()),
            mu_bin,
            "host",
            "--stdio",
        ],
    });
    let sources = json!([["/usr/bin/printf", "%s\\n", far_row.to_string()]]);
    let env = Env::new(&format!("[sessions]\nsources = {sources}\n"), model());
    std::fs::write(env.home.join("models.toml"), "[models.\"local/local-only\"]\ncontext_window = 100000\n")
        .expect("local models.toml");

    let mut app = App::launch(cx);
    let local_view = app.session();
    app.click("chip-model");
    app.wait_for("the local draft's model picker", |app| {
        app.vcx.read_entity(&local_view, |v, cx| v.model_choices(cx).iter().any(|m| m == "local/local-only"))
    });
    app.press("escape");
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "far"))
    });

    send(&mut app, "/remote new far");
    let remote_view = app.newest_session();
    app.click("chip-model");
    app.wait_for("the remote draft's model picker to refresh from far", |app| {
        app.vcx.read_entity(&remote_view, |v, cx| {
            let models = v.model_choices(cx);
            models.iter().any(|m| m == "remote/remote-only") && !models.iter().any(|m| m == "local/local-only")
        })
    });

    app.press("escape");
    // Switching the draft back to this machine refreshes the picker back to local models.
    app.click("place-host");
    app.wait_for("the host pop-up", |app| app.bounds(row_id(0)).is_some());
    app.click(row_id(0));
    app.click("chip-model");
    app.wait_for("the model picker to refresh back to local", |app| {
        app.vcx.read_entity(&remote_view, |v, cx| {
            let models = v.model_choices(cx);
            models.iter().any(|m| m == "local/local-only") && !models.iter().any(|m| m == "remote/remote-only")
        })
    });
}

/// A draft on a remote shows the remote's default model, not this machine's, and this machine's again once it is
/// moved back.
#[gpui::test]
fn a_remote_draft_shows_the_remote_default_model(cx: &mut TestAppContext) {
    use crate::views::session::row_id;

    let far_home = mu_testutil::tmp();
    std::fs::write(far_home.path().join("models.toml"), "[sets.main]\ndefault = \"remote/remote-only:high\"\n")
        .expect("remote models.toml");
    let far_row = json!({
        "remote": "far",
        "new": ["true"],
        "host": [
            "env",
            format!("MU_TEST_HOME={}", far_home.path().display()),
            format!("MU_HOME={}", far_home.path().display()),
            format!("HOME={}", far_home.path().display()),
            mu_bin().display().to_string(),
            "host",
            "--stdio",
        ],
    });
    let sources = json!([["/usr/bin/printf", "%s\\n", far_row.to_string()]]);
    let _env = Env::new(&format!("[sessions]\nsources = {sources}\n"), model());

    let mut app = App::launch(cx);
    let view = app.session();
    let chip = |app: &App| app.vcx.read_entity(&view, |v, _| v.model_chip());
    let local = ("anthropic/claude-sonnet-5-5".to_string(), "default".to_string());
    assert_eq!(chip(&app), local);
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "far"))
    });

    app.click("place-host");
    let rows = app.vcx.read_entity(&view, |v, _| v.place_rows());
    let at = rows.iter().position(|r| r == "far").unwrap_or_else(|| panic!("no row for far in {rows:?}"));
    app.wait_for("the host pop-up", |app| app.bounds(row_id(at)).is_some());
    app.click(row_id(at));
    app.wait_for("the remote's default in the chip", |app| {
        chip(app) == ("remote/remote-only".to_string(), "high".to_string())
    });

    app.click("place-host");
    app.wait_for("the host pop-up", |app| app.bounds(row_id(0)).is_some());
    app.click(row_id(0));
    app.wait_for("this machine's default in the chip", |app| chip(app) == local);
}

/// Models hidden in the picker are written to the host's `models.toml`, leave the picker without the session
/// switching, and can all be shown again.
#[gpui::test]
fn models_are_hidden_and_shown_from_the_picker(cx: &mut TestAppContext) {
    let env = Env::new("", model());
    let config = env.home.join("models.toml");
    std::fs::write(
        &config,
        "[sets.main]\ndefault = \"anthropic/claude-sonnet-5-5\"\n\
         [models.\"local/only-a\"]\ncontext_window = 100000\n\
         [models.\"local/only-b\"]\ncontext_window = 100000\n",
    )
    .expect("models.toml");
    let mut app = App::launch(cx);
    let view = app.session();
    let labels = |app: &mut App, view: &gpui::Entity<crate::session::SessionView>| {
        app.vcx.read_entity(view, |v, cx| v.picker_labels(cx))
    };
    let excluded = || mu_base::model_config::parse(&std::fs::read_to_string(&config).unwrap()).0.picker_exclude;

    app.click("chip-model");
    app.wait_for("the models to be listed", |app| {
        app.vcx.read_entity(&view, |v, cx| v.model_choices(cx).iter().any(|m| m == "local/only-b"))
    });
    app.type_text("only-");
    assert_eq!(labels(&mut app, &view), ["local/only-a", "local/only-b"]);
    app.click("chip-models-edit");
    app.click("chip-choice-0");
    app.wait_for("the first model to be hidden", |_| excluded() == ["local/only-a"]);
    app.press("down enter");
    app.wait_for("both models to be hidden", |_| excluded() == ["local/only-a", "local/only-b"]);
    app.press("escape");
    app.wait_for("the filtered picker to list neither", |app| labels(app, &view).is_empty());

    // Reopened with every match of the filter hidden, the footer still reaches the list.
    app.press("escape escape");
    app.click("chip-model");
    app.type_text("only-");
    app.press("enter enter");
    app.wait_for("the first model to be shown", |_| excluded() == ["local/only-b"]);
    app.click("chip-models-done");
    app.wait_for("it to be back in the picker", |app| labels(app, &view) == ["local/only-a"]);
    app.vcx.read_entity(&view, |v, cx| assert!(v.is_draft() && !v.model_choices(cx).is_empty()));
}

/// A tile on a remote's agent comes back after a restart, attached, with its conversation.
#[gpui::test]
fn a_remote_tile_is_restored_after_a_restart(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;
    app.wait_for("the workspace to be saved", |_| {
        std::fs::read_to_string(env.home().windows_file()).is_ok_and(|t| t.contains("here/") && t.contains("attach"))
    });
    // Quitting leaves the remote's agent running: it is not the app's.
    close_as_quit(&mut app);
    assert_eq!(env.agents().len(), 1, "the remote agent outlives the window");

    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the conversation to come back", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    assert!(!app.vcx.read_entity(&view, |v, _| v.is_draft()), "the tile is the agent, not a draft");
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.host_name().to_string()), "here");
    assert_eq!(env.agents().len(), 1, "no second agent was started: {:?}", env.agents());
    assert_eq!(env.agents()[0].id, id);
}

/// A model that explains each step before calling `bash`.
fn explaining_model() -> Say {
    Arc::new(|body: &str| {
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results == 0 {
            let call = json!({"command": "/bin/cat gate; echo first"});
            thought_text_and_tool_reply("start it", "I will start the job.", "t1", "bash", &call)
        } else if results == 1 {
            let call = json!({"command": "echo second"});
            thought_text_and_tool_reply("answer the question", "A loop is running.", "t2", "bash", &call)
        } else {
            text_reply("all done")
        }
    })
}

/// What the tile holds, in order: the assistant's prose, the user's prompts and the tool calls and their results.
fn spoken(view: &Entity<SessionView>, app: &mut App) -> Vec<String> {
    use mu_front::block::Block;
    app.vcx.read_entity(view, |v, _| {
        v.agent()
            .entries()
            .iter()
            .filter_map(|e| match &e.block {
                Block::Prose { md, .. } => Some(format!("said: {}", md.src)),
                Block::UserPrompt { text, .. } => Some(format!("asked: {text}")),
                Block::Call(c) => Some(format!("call: {}", c.name)),
                Block::Result { .. } | Block::Tool(_) => Some("result".to_string()),
                _ => None,
            })
            .collect()
    })
}

/// A model message that thinks, says something and calls a tool keeps what it said, also when a prompt is sent while
/// the tool runs and is taken in before the next message.
#[gpui::test]
fn what_a_reply_says_before_its_tool_call_stays_when_a_prompt_arrives_while_the_call_runs(cx: &mut TestAppContext) {
    use std::os::unix::fs::OpenOptionsExt;

    let env = Env::new("[permissions]\nmode = \"yolo\"\n", explaining_model());
    let gate = env.work.join("gate");
    assert!(std::process::Command::new("mkfifo").arg(&gate).status().unwrap().success());
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "start it");
    let mut writer = None;
    app.wait_for("the first call to open the pipe", |_| {
        writer = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&gate).ok();
        writer.is_some()
    });
    let question = "what are you running now?";
    send(&mut app, question);
    app.wait_for("the agent to receive the question", |app| {
        app.vcx.read_entity(&view, |v, _| !v.agent().queued.steer.is_empty() || v.transcript_text().contains(question))
    });
    drop(writer);
    app.wait_for("the end", |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("all done")));
    let heard = spoken(&view, &mut app);
    let place = |what: &str| {
        heard.iter().position(|s| s.contains(what)).unwrap_or_else(|| panic!("{what:?} is not in {heard:?}"))
    };
    let (first, asked, second) = (place("I will start the job."), place(question), place("A loop is running."));
    assert!(first < asked && asked < second, "in the order said: {heard:?}");
    // What a message says comes before the calls it makes.
    let first_call = heard.iter().position(|s| s.starts_with("call:") || s == "result").expect("a call");
    assert!(first < first_call, "the text comes before its call: {heard:?}");
}

/// A remote whose start command fails gives the message back and says why.
#[gpui::test]
fn a_remote_start_that_fails_puts_the_prompt_back(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "broken", env.work.path());
    let view = app.session();
    send(&mut app, "first words");
    app.wait_for("the failure", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "connection"));
    app.vcx.read_entity(&view, |v, cx| {
        assert_eq!(v.composer_text(cx), "first words", "the message is back in the composer");
        assert!(v.is_draft(), "the tile is still a draft");
        assert!(v.dock_line().contains("broken: no route to host"), "{}", v.dock_line());
    });
    assert!(env.agents().is_empty());
}

fn fleet_env() -> Env {
    Env::with_fleet("[permissions]\nmode = \"ask\"\n", model())
}

#[gpui::test]
fn dismissing_software_updates_leaves_stale_agent_actions_alone(cx: &mut TestAppContext) {
    let env = fleet_env();
    let mut app = App::launch(cx);
    app.wait_for("Review software updates", |app| app.bounds("software").is_some());
    app.click("dismiss-software");
    app.wait_for("the notice to go", |app| app.bounds("software").is_none());
    assert!(app.bounds("update-0").is_some());
    assert!(!env.home.join("old-updated").exists());
}
#[gpui::test]
fn a_remote_release_offers_review_without_installing(cx: &mut TestAppContext) {
    let env = fleet_env();
    let mut app = App::launch(cx);
    app.wait_for("Review software updates", |app| app.bounds("software").is_some());
    app.click("software");
    assert!(!env.home.join("old-updated").exists());
}

/// The Updates card lists a remote whose agents run an older build; its `Update` runs the remote's update command
/// off the window's thread, and the card goes once the next poll finds nothing stale.
#[gpui::test]
fn the_updates_card_updates_a_remote_with_stale_agents(cx: &mut TestAppContext) {
    let env = fleet_env();
    let mut app = App::launch(cx);
    app.wait_for("the Updates card", |app| app.bounds("update-0").is_some());
    assert!(app.bounds("update-all").is_some(), "the card's header offers Update All");
    assert!(!env.home.join("stale-updated").exists(), "listing the remote does not update it");
    app.click("update-0");
    app.wait_for("the update to run", |_| env.home.join("stale-updated").exists());
    app.wait_for("the card to go", |app| app.bounds("update-0").is_none());
}

/// A remote behind this mu's wire: its tile says so in a banner under the header. `Retry` (by key) attaches again
/// and meets the same wall; `Update <host>` runs the remote's update and attaches again, on the new wire.
#[gpui::test]
fn a_wire_mismatch_banner_retries_and_updates_the_remote(cx: &mut TestAppContext) {
    let env = fleet_env();
    let mut app = App::launch(cx);
    app.wait_for("the remote's agent to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_agent_ids().iter().any(|id| id == "oldagent"))
    });
    send(&mut app, "/remote attach oldagent");
    let view = app.newest_session();
    let log = env.home.join("old-attaches");
    let attaches = || std::fs::read_to_string(&log).unwrap_or_default().lines().map(String::from).collect::<Vec<_>>();
    let behind = format!("is behind (wire 25; this mu speaks {}–{})", mu_base::wire::MIN_WIRE, mu_base::wire::WIRE);
    let banner = |app: &mut App| app.vcx.read_entity(&view, |v, _| v.dock_line().contains(&behind));
    app.wait_for("the banner", banner);
    assert!(app.bounds("dock-primary").is_some() && app.bounds("dock-button-0").is_some(), "Update and Retry");
    assert_eq!(attaches(), ["25"]);

    app.press("r");
    app.wait_for("the second attach", |_| attaches().len() == 2);
    app.wait_for("the banner again", banner);

    app.click("dock-primary");
    app.wait_for("the update to run", |_| env.home.join("old-updated").exists());
    app.wait_for("the attach on the new wire", |_| attaches().last().is_some_and(|w| w == "27"));
    app.wait_for("the banner to go", |app| app.vcx.read_entity(&view, |v, _| !v.dock_line().contains("is behind")));
}

#[gpui::test]
fn ask_footer_keeps_other_and_skip_beside_submit(cx: &mut TestAppContext) {
    let _env = Env::new(
        "",
        Arc::new(|body| {
            if is_title_request(body) {
                text_reply("A title")
            } else if body.contains("history: (skipped)") {
                text_reply("History decision skipped")
            } else {
                tool_reply(
                    "history",
                    "ask",
                    &json!({"questions": [{
                        "id": "history", "question": "When should older messages load?",
                        "context": "The full history is available on the host.",
                        "options": [{"label": "On demand"}, {"label": "On open"}]
                    }]}),
                )
            }
        }),
    );
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "configure history");
    app.wait_for("the ask footer", |app| app.bounds("dock-row-3").is_some());
    let submit = app.bounds("dock-primary").unwrap();
    for id in ["dock-row-2", "dock-row-3"] {
        assert_eq!(app.bounds(id).unwrap().center().y, submit.center().y);
    }
    app.click("dock-row-3");
    app.wait_for("Skip to reach the model", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("History decision skipped"))
    });
}

/// The fake model for the artifact journeys: `show images` asks about three pictures, `show page` asks about a
/// document, a page and a file; the user's answer is repeated back.
fn artifact_model() -> Say {
    Arc::new(|body: &str| {
        let calls = body.matches("show images").count() + body.matches("show page").count();
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results < calls {
            let options = if body.rfind("show page") > body.rfind("show images") {
                json!([
                    {"label": "Notes", "artifact": "notes.md"},
                    {"label": "Site", "artifact": "https://example.com/mockup"},
                    {"label": "Mockup", "artifact": "mockup.html"}
                ])
            } else {
                json!([
                    {"label": "Red", "artifact": "red.png"},
                    {"label": "Green", "artifact": "green.png"},
                    {"label": "Blue", "artifact": "blue.png"}
                ])
            };
            let ask = json!({"questions": [{"id": "pick", "question": "Which one?", "options": options}]});
            tool_reply(&format!("a{calls}"), "ask", &ask)
        } else {
            let said: String =
                body.rsplit("pick: ").next().unwrap_or("").chars().take_while(|c| c.is_alphanumeric()).collect();
            text_reply(&format!("the user picked {said}"))
        }
    })
}

/// An ask whose options carry artifacts: the strip and the artifact come up, the arrows and the digits work, the
/// answer reaches the agent, and the model hears which option was chosen.
#[gpui::test]
fn an_ask_with_artifacts_shows_them_and_its_answer_reaches_the_agent(cx: &mut TestAppContext) {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
    let env = Env::new("", artifact_model());
    for name in ["red.png", "green.png", "blue.png"] {
        std::fs::write(env.work.path().join(name), [PNG, name.as_bytes()].concat()).unwrap();
    }
    std::fs::write(env.work.path().join("notes.md"), "# Notes\n\nthe plan in words").unwrap();
    std::fs::write(env.work.path().join("mockup.html"), "<h1>mockup</h1>").unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    let state = |app: &mut App| app.vcx.read_entity(&view, |v, _| v.artifact_state());

    // layout A, the default: the artifact fills the tile, the strip is the dock
    send(&mut app, "show images");
    app.wait_for("the ask", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "ask"));
    app.wait_for("the first picture", |app| state(app) == "Red: image");
    assert!(app.bounds("artifact-surface").is_some() && app.bounds("dock-row-2").is_some());
    app.press("right");
    app.wait_for("the next picture", |app| state(app) == "Green: image");
    app.press("3");
    app.wait_for("the first turn to finish with the chosen answer", |app| {
        app.vcx.read_entity(&view, |v, _| !v.agent().busy() && v.transcript_text().contains("the user picked Blue"))
    });
    assert_eq!(state(&mut app), "none", "the ask is over and the artifacts are gone");

    // layout B: a document, a page and a file, in a pane beside the session
    view.update(&mut app.vcx, |v, cx| v.set_ask_layout(mu_base::config::AskLayout::Beside, cx));
    send(&mut app, "show page");
    app.wait_for("the second ask", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "ask"));
    app.wait_for("the document", |app| state(app) == "Notes: document 0..26 of 26");
    assert!(app.vcx.read_entity(&view, |v, _| v.artifact_pane_shown()));
    app.press("down");
    app.wait_for("the page", |app| state(app) == "Site: link");
    app.wait_for("its card", |app| app.bounds("artifact-open").is_some());
    app.click("artifact-open");
    assert_eq!(app.vcx.opened_url().as_deref(), Some("https://example.com/mockup"), "the button opens the page");
    app.press("down");
    app.wait_for("the file", |app| state(app) == "Mockup: link");
    app.press("1");
    app.wait_for("the second answer", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the user picked Notes"))
    });
}

/// Stopping a local agent leaves the tile in `Exited` with `Restart`; pressing Return restarts it in place on the
/// same session so the prior conversation returns and new prompts work.
#[gpui::test]
fn a_stopped_local_agent_can_be_restarted_in_place(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "first hello");
    wait_for_reply(&mut app, &view, "the first reply", "hello from the fake");
    let id = env.agents().remove(0).id;

    crate::guard::background(|| crate::launch::stop_agent(&env.mu(), &id)).expect("stop the agent");
    app.wait_for("the exited dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    assert!(app.bounds("dock-primary").is_some(), "Restart button is shown");

    app.press("enter");
    app.wait_for("the restarted agent to attach", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one resumed agent runs");
    assert_eq!(env.agents()[0].id, id, "the same session id was resumed");
    assert!(env.started().contains(&id), "the restarted agent stays tracked for quit");

    send(&mut app, "second hello");
    app.wait_for("the follow-up reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("hello from the fake").count() >= 2)
    });
}

#[gpui::test]
fn two_polls_missing_the_tiles_uuid_reconnect_and_catch_up(cx: &mut TestAppContext) {
    use crate::binding::Phase;
    use mu_base::events::AgentEvent;
    use mu_base::wire::{AgentLine, WIRE, WireEvent, to_line};

    let env = env();
    let write = |name, text: &str| std::fs::write(env.home.join(name), text).expect("write reconnect fixture");
    // Keep serving the original pipe until the bridge drops it. There is no EOF or user action to trigger retry.
    write(
        "attach",
        r#"
cd "$1" || exit 1
IFS= read -r hello || exit 1
if [ -e hellos ]; then replay=replay-again; else replay=replay-first; fi
printf '%s\n' "$hello" >> hellos
cat hello
IFS= read -r settle || exit 1
cat settle "$replay"
# Drain client input without closing the protocol's stdout.
while IFS= read -r ignored; do :; done
"#,
    );
    let host = json!({"home": "/tmp", "profile_home": "/tmp", "tmp": "/tmp", "cwd": "/tmp"});
    let line = |message| to_line(&message) + "\n";
    write("hello", &line(AgentLine::Hello { wire: WIRE, min_wire: None, version: "test".into(), host, codec: None }));
    write("settle", &line(AgentLine::HostReply { id: u64::MAX - 1, result: Err("no such call".into()) }));
    for (file, text) in [("replay-first", "original history"), ("replay-again", "history from reconnect")] {
        let prompt = WireEvent::Event(AgentEvent::user_prompt(text));
        write(file, &(line(AgentLine::Event(prompt)) + &line(AgentLine::Event(WireEvent::CaughtUp))));
    }

    // Publish both misses together so even a ticker poll between test assertions gets the next miss.
    write(
        "source",
        r#"
cd "$1" || exit 1
if [ -d misses ]; then
    for miss in misses/first misses/second; do
        if [ -f "$miss" ]; then
            mv "$miss" "$miss.served" || exit 1
            exec cat "$miss.served"
        fi
    done
fi
exec cat row
"#,
    );
    let argv = |script| json!(["/bin/sh", env.home.join(script), env.home.path()]);
    write("config.toml", &format!("[sessions]\nsources = [{}]\n", argv("source")));
    let put_row = |file, title, clients: Value| {
        let row = json!({"id": "reconnect-agent", "cwd": "/tmp", "started": 1, "title": title,
                         "host": "far", "attach": argv("attach"), "clients": clients});
        write("row-tmp", &format!("{row}\n"));
        std::fs::rename(env.home.join("row-tmp"), env.home.join(file)).expect("publish the listing atomically");
    };
    // Until the fixture knows the tile's UUID, the source has no client evidence, not an empty client list.
    put_row("row", "Initial listing", Value::Null);
    let hellos = || {
        std::fs::read_to_string(env.home.join("hellos"))
            .expect("the attach recorded its hello")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a client hello"))
            .collect::<Vec<_>>()
    };

    let mut app = App::launch(cx);
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    let listed = |app: &mut App, title: &str| {
        app.vcx.read_entity(&hub, |h, _| h.roster().remote.iter().any(|row| row.title.as_deref() == Some(title)))
    };
    let poll = |app: &mut App| hub.update(&mut app.vcx, |h, cx| h.poll(cx));
    app.wait_for("the agent's first listing", |app| listed(app, "Initial listing"));
    send(&mut app, "/remote attach reconnect-agent");
    let view = app.newest_session();
    let caught_up = |app: &mut App, text: &str| {
        app.vcx.read_entity(&view, |v, _| v.phase() == Phase::Live && v.transcript_text().contains(text))
    };
    app.wait_for("the original catch-up", |app| caught_up(app, "original history"));
    let first = hellos();
    assert_eq!(first.len(), 1);
    let first = &first[0]["hello"];
    let id = first["client"].as_str().expect("a client id in the first hello");
    uuid::Uuid::parse_str(id).expect("the client id is a UUID");
    assert_eq!(first["reconnect"], false);
    let host = first["host"].as_str().expect("a host in the first hello");
    let client = |id: &str| json!({"host": host, "since": 1, "client_id": id, "observer": true});
    let other = uuid::Uuid::new_v4().to_string();
    assert_ne!(other, id);
    put_row("row", "Tile listed", json!([client(id), client(&other)]));
    poll(&mut app);
    app.wait_for("a healthy poll with the tile live", |app| {
        listed(app, "Tile listed") && caught_up(app, "original history")
    });
    assert_eq!(hellos().len(), 1, "the original connection is still open before the misses");

    std::fs::create_dir(env.home.join("queued-misses")).expect("the staged poll listings");
    put_row("queued-misses/first", "First miss", json!([client(&other)]));
    put_row("queued-misses/second", "Second miss", json!([client(&other)]));
    std::fs::rename(env.home.join("queued-misses"), env.home.join("misses")).expect("publish both misses at once");
    poll(&mut app);
    app.wait_for("the same tile to catch up after the second miss", |app| caught_up(app, "history from reconnect"));
    assert!(env.home.join("misses/first.served").exists() && env.home.join("misses/second.served").exists());
    let all = hellos();
    assert_eq!(all.len(), 2, "the two misses triggered exactly one new handshake");
    assert_eq!(all[1]["hello"]["reconnect"], true);
    assert_eq!(all[1]["hello"]["client"], id, "the reconnect reused the tile's UUID");
}

fn drop_agent(env: &Env, app: &mut App, draft: &str) -> String {
    let view = app.session();
    send(app, "before crash");
    wait_for_reply(app, &view, "the reply", "hello from the fake");
    if !draft.is_empty() {
        app.type_text(draft);
    }
    let id = env.agents().remove(0).id;
    let rec: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(env.home.join("run").join(format!("{id}.json"))).expect("owner record"),
    )
    .expect("owner json");
    let pid = rec["pid"].as_i64().expect("agent pid") as i32;
    // SAFETY: kills the test's own detached agent process.
    unsafe { libc::kill(pid, libc::SIGKILL) };

    app.wait_for("reconnecting dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("reconnecting")));
    id
}

#[gpui::test]
fn typing_a_space_across_a_disconnect_keeps_the_draft_instead_of_restarting(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    drop_agent(&env, &mut app, "keep");
    app.press("space");
    app.vcx.read_entity(&view, |v, _| assert!(v.dock_line().contains("reconnecting"), "Space restarted the agent"));
    app.type_text("this draft");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "keep this draft"));
    app.press("tab enter");
    app.vcx.read_entity(&view, |v, cx| {
        assert_eq!(v.phase(), crate::binding::Phase::Detached, "Tab selects Cancel");
        assert_eq!(v.composer_text(cx), "keep this draft");
    });
}

#[gpui::test]
fn confirming_a_crash_does_not_take_keys_from_an_existing_draft(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    let id = drop_agent(&env, &mut app, "keep");
    app.wait_for("confirmed exit", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    app.press("space n");
    app.type_text("otes");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "keep notes"));
    app.press("shift-tab enter");
    app.wait_for("the restarted agent", |app| app.vcx.read_entity(&view, |v, _| v.ready()));
    assert_eq!(env.agents()[0].id, id);
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "keep notes"));
}

#[gpui::test]
fn a_killed_local_agent_can_be_restarted_from_reconnecting(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    let id = drop_agent(&env, &mut app, "");
    app.press("enter");
    app.wait_for("the restarted agent to attach", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one resumed agent runs after SIGKILL");
    assert_eq!(env.agents()[0].id, id, "the same session id was resumed");
    send(&mut app, "after crash");
    app.wait_for("the reply after restart", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("hello from the fake").count() >= 2)
    });
}

#[gpui::test]
fn a_detached_tile_whose_agent_is_gone_says_it_exited(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;
    let rec: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(env.home.join("run").join(format!("{id}.json"))).expect("owner record"),
    )
    .expect("owner json");
    let pid = rec["pid"].as_i64().expect("agent pid") as i32;
    // SAFETY: kills the test's own detached agent process.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    app.wait_for("reconnecting dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("reconnecting")));
    app.press("escape");
    app.wait_for("the detached dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("Detached")));
    app.wait_for("the polls to find the agent gone", |app| {
        app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited"))
    });
    assert!(app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("no longer running")));
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.phase()), crate::binding::Phase::Exited);
}

#[gpui::test]
fn stop_agent_can_keep_the_remote_tile_open(cx: &mut TestAppContext) {
    let env = Env::with_remote("[gui]\nclose_tile_on_stop = false\n", model());
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    let view = app.session();
    send(&mut app, "hi remote");
    app.wait_for("the remote reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    app.wait_for("the agent's row", |app| app.shell.read_with(&app.vcx, |s, _| !s.remote_agent_ids().is_empty()));
    view.update_in(&mut app.vcx, |_, _, cx| cx.emit(crate::session::SessionEvent::StopAgent));
    app.wait_for("the remote agent to stop", |_| env.agents().is_empty());
    app.wait_for("the exited dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    assert_eq!(app.session(), view);
}

/// Stopping a remote agent leaves the tile in `Exited` with `Restart`; pressing Return runs `new --resume <id>` on
/// the remote and reattaches the same tile with its conversation intact.
#[gpui::test]
fn a_stopped_remote_agent_can_be_restarted_in_place(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    let view = app.session();
    send(&mut app, "hi remote");
    app.wait_for("the first remote reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;

    crate::guard::background(|| crate::launch::stop_agent(&env.mu(), &id)).expect("stop the remote agent");
    app.wait_for("the remote exited dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    app.press("enter");
    app.wait_for("the remote agent to restart and replay", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one remote agent runs after restart");
    assert_eq!(env.agents()[0].id, id, "the same remote session id was resumed");
    assert!(env.started().ids().is_empty(), "a restarted remote agent is not tracked in local started.json");
    send(&mut app, "still there");
    app.wait_for("the follow-up remote reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("hello from the fake").count() >= 2)
    });
}

#[gpui::test]
fn new_agent_on_an_exited_remote_tile_keeps_its_folder(cx: &mut TestAppContext) {
    let env = remote_env();
    let run_remote = |args: &[&str]| {
        let output = std::process::Command::new(&env.mu).arg("remote").args(args).output().expect("mu remote");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        output.stdout
    };
    // A relative folder is the remote login's, which is the home.
    std::fs::create_dir_all(env.home.join("remote-project")).unwrap();
    run_remote(&["new", "here", "--dir", "remote-project"]);
    let agent = env.agents().remove(0);
    let dir = PathBuf::from(agent.cwd);

    // Keep the last listing so the agent exits between discovery and the first attach, before it reports its cwd.
    let listing = env.home.join("last-remote-listing");
    std::fs::write(&listing, run_remote(&["rows", "here"])).expect("the last remote listing");
    crate::launch::stop_agent(&env.mu(), &agent.id).expect("stop the remote agent");
    let sources = json!([["/bin/cat", listing]]);
    std::fs::write(
        env.home.join("config.toml"),
        format!("[sessions]\nsources = {sources}\n[remote.here]\nhost = 'here'\n"),
    )
    .expect("config.toml");

    let mut app = App::launch(cx);
    assert_ne!(dir, crate::launch::start_dir(), "the remote folder differs from the app's start dir");
    app.wait_for("the remote agent to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_agent_ids().contains(&agent.id))
    });
    send(&mut app, &format!("/remote attach {}", agent.id));
    let view = app.newest_session();
    app.wait_for("the remote exited dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    app.press("n");

    let draft = app.newest_session();
    assert_eq!(
        app.vcx.read_entity(&draft, |v, _| v.draft_place()),
        Some((crate::places::DraftHost::Remote("here".into()), dir)),
        "New Agent must use the exited agent's actual remote folder"
    );
}

/// A window's profile is its own value: the agents it starts and lists belong to that profile whatever profile the
/// process's environment names, and the default profile reads no profile from the environment at all.
#[test]
fn a_windows_agents_belong_to_its_profile_whatever_the_process_says() {
    let env = env();
    // SAFETY: `Env` holds the turn on the process's environment, and puts `MU_PROFILE` back when it is dropped.
    unsafe { std::env::set_var("MU_PROFILE", "elsewhere") };
    let under =
        |profile: Option<&str>| launch::Mu::with_bin(&env.mu, &env.home().with_profile(profile.map(Into::into)));
    let (work, default, elsewhere) = (under(Some("work")), under(None), under(Some("elsewhere")));
    let start = |mu: &launch::Mu| {
        crate::guard::background(|| launch::start_agent(mu, env.work.path(), &launch::AgentStart::default()))
            .expect("an agent")
    };
    let listed = |mu: &launch::Mu| -> Vec<String> {
        crate::guard::background(|| launch::list_agents(mu)).expect("mu agent list").into_iter().map(|a| a.id).collect()
    };
    let (in_work, in_default) = (start(&work), start(&default));
    assert_eq!(listed(&work), std::slice::from_ref(&in_work), "a window on `work` has the agent it started");
    assert_eq!(
        listed(&default),
        std::slice::from_ref(&in_default),
        "the default profile ignores the profile the environment names"
    );
    assert!(listed(&elsewhere).is_empty(), "the environment's profile is no window's");
    for (mu, id) in [(&work, &in_work), (&default, &in_default)] {
        crate::guard::background(|| launch::stop_agent(mu, id)).expect("the agent stops");
    }
}

fn count_windows(app: &mut App) -> usize {
    app.vcx.update(|_, cx| crate::windows::all(cx).len())
}

/// The agent list of `app`'s window, showing every agent.
fn list_of_all(app: &mut App) -> Entity<crate::tile_views::TileView> {
    use crate::tile_views::TileEvent;
    use crate::views::agents::{Head, Outcome};
    let list = app.shell.read_with(&app.vcx, |s, _| s.agent_list()).expect("the agent list");
    let all = Head::Scope(mu_base::config::AgentScope::All);
    list.update(&mut app.vcx, |_, cx| cx.emit(TileEvent::Agents(Outcome::Head(all))));
    list
}

fn click_only_agent(app: &mut App, id: &str) {
    let list = list_of_all(app);
    // Until the live watch catches up, All can show the same conversation under a Recent key.
    app.wait_for("the sole live agent's row to be laid out", |app| {
        app.vcx.read_entity(&list, |l, _| matches!(l.agents_shown().as_slice(), [key] if key == id))
            && app.bounds("agent-row-0").is_some()
    });
    app.click("agent-row-0");
}

/// A second launch hands its request to the running app over the socket in the `MU_HOME`: a profile with no window
/// gets one, and one that has a window gets it brought forward, with no second window.
#[gpui::test]
fn a_second_launch_opens_or_brings_forward_the_window_of_its_profile(cx: &mut TestAppContext) {
    use crate::handoff::{self, Offer, Request};
    let env = env();
    let mut app = App::launch(cx);
    let socket = mu_common::paths::Home::from_env().gui_socket();
    assert!(socket.starts_with(env.home.path()), "the socket follows the test's MU_HOME");
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    crate::guard::background(|| handoff::serve(handoff::listen(&socket).expect("the socket"), tx));
    app.vcx.update(|_, cx| crate::app::listen_for_launches(cx, socket.clone(), rx));
    let launch_with = |app: &mut App, profile: Option<&str>| {
        let (socket, request) = (socket.clone(), Request::open(profile.map(str::to_string)));
        let client = std::thread::spawn(move || handoff::offer(&socket, &request, Duration::from_secs(5)));
        app.wait_for("the running app to answer the second launch", |_| client.is_finished());
        assert_eq!(client.join().expect("the client"), Ok(Offer::Handed));
    };
    let windows = |app: &mut App| app.vcx.update(|_, cx| crate::windows::all(cx).len());
    let front_profile = |app: &mut App| {
        app.vcx.update(|_, cx| crate::windows::active(cx).and_then(|e| e.home.profile().map(str::to_string)))
    };

    launch_with(&mut app, None);
    app.vcx.run_until_parked();
    assert_eq!(windows(&mut app), 1, "no profile named: the front window comes forward, no window opens");

    launch_with(&mut app, Some("other"));
    app.wait_for("the window of the profile asked for", |app| windows(app) == 2);
    let opened = app.vcx.update(|_, cx| crate::windows::all(cx)[1].home.profile().map(str::to_string));
    assert_eq!(opened.as_deref(), Some("other"));

    app.vcx.update(|window, _| window.activate_window());
    assert_eq!(front_profile(&mut app), None, "the first window is in front");
    launch_with(&mut app, Some("other"));
    app.wait_for("the window of that profile to come forward", |app| front_profile(app).as_deref() == Some("other"));
    assert_eq!(windows(&mut app), 2, "a profile that has a window gets no second one");
}

/// A window on another profile lists that profile's agents and no other: each window is its own profile's.
#[gpui::test]
fn a_window_on_another_profile_lists_only_that_profiles_agents(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    let mut app = App::launch(cx);
    let here = env.start_agent(&launch::AgentStart::default());
    let there = env.start_agent_in(&other, &launch::AgentStart::default());
    let mut second = app.open_window(cx, Some("other"));
    let (first_list, second_list) = (list_of_all(&mut app), list_of_all(&mut second));
    app.wait_for("each window to list its own profile's agent", |app| {
        second.vcx.update(|window, cx| window.draw(cx).clear(cx));
        app.vcx.read_entity(&first_list, |l, _| l.agents_shown() == [here.clone()])
            && second.vcx.read_entity(&second_list, |l, _| l.agents_shown() == [there.clone()])
    });
    let profile = second.shell.read_with(&second.vcx, |s, _| s.home().profile().map(str::to_string));
    assert_eq!(profile.as_deref(), Some("other"));
    let mu = launch::Mu::with_bin(&env.mu, &other);
    crate::guard::background(|| launch::stop_agent(&mu, &there)).expect("the agent stops");
}

#[gpui::test]
fn windows_on_one_profile_share_one_hub_and_notify_once(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let second = app.open_window(cx, None);
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    let same = second.shell.read_with(&second.vcx, |s, _| s.hub());
    assert_eq!(hub.entity_id(), same.entity_id(), "the windows of a profile share its hub");
    assert_eq!(app.vcx.read_entity(&hub, |h, _| h.windows()), 2);
    let other = app.open_window(cx, Some("other"));
    let apart = other.shell.read_with(&other.vcx, |s, _| s.hub());
    assert_ne!(hub.entity_id(), apart.entity_id(), "another profile has a hub of its own");
    let posted = hub.update(&mut app.vcx, |h, _| h.record_posts());
    let watch = hub.read_with(&app.vcx, |h, _| h.watch().clone());
    watch.update(&mut app.vcx, |_, cx| {
        cx.emit(crate::watch::WatchEvent::Notify { agent: "a1".into(), kind: mu_base::config::NotifyKind::TurnEnd })
    });
    app.wait_for("the turn's end to be notified", |_| !posted.borrow().is_empty());
    app.drain();
    assert_eq!(posted.borrow().len(), 1, "one finished turn, one notification: {:?}", posted.borrow());
}

/// New Window opens a window on the focused window's profile; Close Window closes one and leaves the others.
#[gpui::test]
fn the_window_keys_open_next_and_close_windows(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("cmd-n");
    app.wait_for("a second window", |app| count_windows(app) == 2);
    app.press("ctrl-x 5 2");
    app.wait_for("a third window", |app| count_windows(app) == 3);
    app.press("ctrl-x 5 0");
    app.wait_for("a window closed", |app| count_windows(app) == 2);
}

#[gpui::test]
fn closing_software_updates_leaves_the_main_window_open(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let main = app.window.window_id();
    let updates = |app: &mut App| app.vcx.update(|_, cx| cx.windows().into_iter().find(|w| w.window_id() != main));
    for menu in [false, true] {
        app.shell.update(&mut app.vcx, |s, cx| s.software_updates(cx));
        let handle = updates(&mut app).expect("the Software Updates window");
        let mut front = VisualTestContext::from_window(handle, cx);
        front.run_until_parked();
        if menu {
            front.update(|window, cx| {
                window.dispatch_action(Box::new(crate::keys::Run { ctx: "window", name: "close_window" }), cx);
            });
        } else {
            front.simulate_keystrokes("cmd-w");
        }
        app.wait_for("Software Updates to close", |app| updates(app).is_none());
        assert_eq!(count_windows(&mut app), 1, "the main window is still open");
    }
}

/// An agent a window shows is not attached a second time: opening it from another window of the profile brings
/// that window forward on its tile.
#[gpui::test]
fn opening_an_agent_shown_in_another_window_brings_that_window_forward(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send_first_turn(&mut app, &view);
    let id = app.vcx.read_entity(&view, |v, _| v.agent_id().map(str::to_string)).expect("the attached agent's id");
    let mut second = app.open_window(cx, None);
    second.vcx.update(|window, _| window.activate_window());
    second.wait_for("the second window to come forward", |second| {
        second.vcx.update(|window, _| window.is_window_active())
    });
    assert!(!app.vcx.update(|window, _| window.is_window_active()), "the first window starts in the background");
    click_only_agent(&mut second, &id);
    second.drain();
    assert!(shown_agents(&mut second).is_empty(), "the second window attached nothing");
    let at_first = app.shell.read_with(&app.vcx, |s, _| s.session_views());
    assert_eq!(at_first, [view], "the first window still shows the same tile");
    app.wait_for("the first window to come forward", |app| app.vcx.update(|window, _| window.is_window_active()));
}

fn finish_turns_in_both_windows(app: &mut App, second: &mut App) {
    let (first_view, second_view) = (app.session(), second.session());
    second.wait_for("the second window's draft", |second| second.vcx.read_entity(&second_view, |v, _| v.is_draft()));
    send(app, "hi");
    send(second, "hi");
    wait_for_reply(app, &first_view, "the first profile's completed reply", "hello from the fake");
    wait_for_reply(second, &second_view, "the second profile's completed reply", "hello from the fake");
}

/// Quit stops the agents the app started under every profile a window is open on, each under its own.
#[gpui::test]
fn quit_stops_the_agents_of_every_open_profile(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    let mut app = App::launch(cx);
    let mut second = app.open_window(cx, Some("other"));
    finish_turns_in_both_windows(&mut app, &mut second);
    for agents in [env.agents(), env.agents_in(&other)] {
        assert_eq!(agents.len(), 1);
        assert!(!agents[0].running && !agents[0].waiting, "Quit needs an idle agent: {agents:?}");
    }
    app.press("cmd-q");
    app.vcx.run_until_parked();
    assert!(!app.vcx.has_pending_prompt(), "idle agents should not prompt on Quit");
    assert!(env.agents().is_empty() && env.agents_in(&other).is_empty(), "Quit stops both profiles' agents");
    let (here, there) =
        (env.started(), crate::guard::background(|| launch::Started::load(&launch::Started::path(&other))));
    assert!(here.ids().is_empty() && there.ids().is_empty(), "{:?} {:?}", here.ids(), there.ids());
}

/// Every window open at quit comes back with its profile, its tabs and its session.
#[gpui::test]
fn two_windows_on_two_profiles_come_back_after_a_quit(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    let mut app = App::launch(cx);
    let mut second = app.open_window(cx, Some("other"));
    finish_turns_in_both_windows(&mut app, &mut second);
    let (here, there) = (env.agents().remove(0).id, env.agents_in(&other).remove(0).id);
    app.wait_for("both windows in windows.json", |_| {
        open_windows(&env).is_some_and(|f| {
            f.windows.len() == 2
                && f.windows[0].workspace.sessions.contains_key(&here)
                && f.windows[1].workspace.sessions.contains_key(&there)
        })
    });
    let saved = open_windows(&env).expect("windows.json");
    assert_eq!(saved.windows.iter().map(|w| w.profile.as_deref()).collect::<Vec<_>>(), [None, Some("other")]);

    // The agents stop as quitting stops them, and the windows go with the app.
    crate::guard::background(|| launch::stop_agent(&env.mu(), &here)).expect("the agent stops");
    crate::guard::background(|| launch::stop_agent(&launch::Mu::with_bin(&env.mu, &other), &there))
        .expect("the agent stops");
    second.vcx.update(|_, cx| crate::windows::quitting(cx));
    second.window.update(&mut second.vcx, |_, window, _| window.remove_window()).expect("the window closes");
    close_as_quit(&mut app);
    assert!(env.agents().is_empty() && env.agents_in(&other).is_empty(), "no agent runs between the two starts");

    let mut app = App::launch(cx);
    let profiles = app.vcx.update(|_, cx| {
        crate::windows::all(cx).iter().map(|e| e.home.profile().map(str::to_string)).collect::<Vec<_>>()
    });
    assert_eq!(profiles, [None, Some("other".to_string())], "both windows are back, each on its profile");
    let mut second = app.nth_window(cx, 1);
    let (first_view, second_view) = (app.session(), second.session());
    app.wait_for("both conversations to come back", |app| {
        second.vcx.update(|window, cx| window.draw(cx).clear(cx));
        app.vcx.read_entity(&first_view, |v, _| v.transcript_text().contains("hello from the fake"))
            && second.vcx.read_entity(&second_view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    assert!(env.agents().is_empty() && env.agents_in(&other).is_empty(), "coming back reads and starts nothing");
    // The first message starts an agent on the session that was read, and only on that one.
    let written_other = app.shell.read_with(&app.vcx, |s, _| s.home().profile().is_some());
    send(&mut app, "again");
    let agents = |of_other: bool| -> Vec<String> {
        let rows = if of_other { env.agents_in(&other) } else { env.agents() };
        rows.into_iter().map(|a| a.id).collect()
    };
    app.wait_for("an agent for the session that was written to", |_| {
        let want = if written_other { &there } else { &here };
        agents(written_other) == [want.clone()]
    });
    assert!(agents(!written_other).is_empty(), "the other window's session is still only read");
}

/// Each window of `windows.json` opens at its saved place with its saved tabs, and the saved front window is the
/// one in front.
#[gpui::test]
fn the_windows_of_windows_json_reopen_with_their_profiles_tabs_and_bounds(cx: &mut TestAppContext) {
    use crate::workspace::OpenWindows;
    let env = env();
    env.profile("other");
    let file = OpenWindows::new(
        0,
        vec![
            saved_window(None, &["one", "two"], (100., 80., 900., 600.)),
            saved_window(Some("other"), &["solo"], (300., 200., 800., 500.)),
        ],
    );
    crate::guard::background(|| file.save_to(&env.home().windows_file())).expect("windows.json is written");
    let mut app = App::launch(cx);
    let mut second = app.nth_window(cx, 1);
    assert_eq!(count_windows(&mut app), 2);
    let names = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.tab_names());
    assert_eq!(names(&mut app), [Some("one".into()), Some("two".into())]);
    assert_eq!(names(&mut second), [Some("solo".into())]);
    let place = |app: &mut App| {
        app.vcx.update(|window, _| match window.window_bounds() {
            gpui::WindowBounds::Windowed(b) => {
                Some((f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)))
            }
            _ => None,
        })
    };
    assert_eq!(place(&mut app), Some((100., 80., 900., 600.)));
    assert_eq!(place(&mut second), Some((300., 200., 800., 500.)));
    let profile = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.home().profile().map(str::to_string));
    assert_eq!((profile(&mut app), profile(&mut second)), (None, Some("other".to_string())));
    let front = app.vcx.update(|_, cx| crate::windows::active(cx).map(|e| e.home.profile().map(str::to_string)));
    assert_eq!(front, Some(None), "the front window of the file is in front");
}

/// A run from before `windows.json` left a workspace and nothing else: one window, as it was.
#[gpui::test]
fn a_workspace_with_no_windows_file_comes_back_as_one_window(cx: &mut TestAppContext) {
    let env = env();
    let old = saved_window(None, &["old one", "old two"], (100., 80., 900., 600.)).workspace;
    crate::guard::background(|| old.save_to(&crate::workspace::path(&env.home()))).expect("workspace.json is written");
    let mut app = App::launch(cx);
    assert_eq!(count_windows(&mut app), 1);
    let names = app.shell.read_with(&app.vcx, |s, _| s.tab_names());
    assert_eq!(names, [Some("old one".into()), Some("old two".into())]);
    app.wait_for("windows.json to list the window", |_| {
        open_windows(&env).is_some_and(|f| f.windows.len() == 1 && f.windows[0].workspace.tabs.len() == 2)
    });
    assert!(!crate::workspace::path(&env.home()).exists(), "the layout moved to windows.json");
}

/// The profiles the open windows run under, in the order they opened.
fn window_profiles(cx: &mut TestAppContext) -> Vec<Option<String>> {
    cx.update(|cx| crate::windows::all(cx).iter().map(|e| e.home.profile().map(str::to_string)).collect())
}

/// A file that lists windows only on other profiles restores them and adds none for the profile the environment names.
#[gpui::test]
fn a_launch_restores_the_windows_of_the_file_and_adds_none_for_the_environments_profile(cx: &mut TestAppContext) {
    use crate::workspace::OpenWindows;
    let env = env();
    env.profile("other");
    let file = OpenWindows::new(0, vec![saved_window(Some("other"), &["solo"], (300., 200., 800., 500.))]);
    crate::guard::background(|| file.save_to(&env.home().windows_file())).expect("windows.json is written");
    let _app = App::launch(cx);
    assert_eq!(window_profiles(cx), [Some("other".to_string())]);
}

/// `--profile` on the command line adds a window on that profile beside the restored ones, and brings it forward.
#[gpui::test]
fn a_profile_asked_for_on_the_command_line_gets_a_window_beside_the_restored_ones(cx: &mut TestAppContext) {
    use crate::workspace::OpenWindows;
    let env = env();
    env.profile("other");
    let file = OpenWindows::new(0, vec![saved_window(Some("other"), &["solo"], (300., 200., 800., 500.))]);
    crate::guard::background(|| file.save_to(&env.home().windows_file())).expect("windows.json is written");
    let mut app = App::launch_as(cx, true);
    assert_eq!(window_profiles(cx), [Some("other".to_string()), None]);
    let front = app.vcx.update(|_, cx| crate::windows::active(cx).map(|e| e.home.profile().map(str::to_string)));
    assert_eq!(front, Some(None), "the profile asked for is in front");
}

/// Every window runs under an explicit profile, the default one included: its children do not inherit the app's.
#[gpui::test]
fn every_windows_profile_is_explicit(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let _second = app.open_window(cx, Some("other"));
    let _third = app.open_window(cx, None);
    let explicit = cx.update(|cx| crate::windows::all(cx).iter().all(|e| e.home.is_explicit()));
    assert!(explicit);
}

/// Closing one of two windows through the should-close path closes it, as the registry has both while the closing
/// window is being updated and `cx` lists only the other.
#[gpui::test]
fn closing_one_of_two_windows_does_not_quit(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let second = app.open_window(cx, None);
    for mut window in [app, second] {
        let closes = window.window.update(&mut window.vcx, |_, _, cx| crate::app::may_close(cx)).expect("update");
        assert!(closes, "with two windows open, closing one only closes it");
    }
}

/// The last window closing (macOS) leaves its profile in `windows.json`, and the Dock icon opens a window on it. The
/// profile's hub outlives the window meanwhile, so its notifications still arrive, and the new window joins it.
#[gpui::test]
fn the_dock_icon_opens_a_window_on_the_profile_the_last_one_had(cx: &mut TestAppContext) {
    let env = env();
    env.profile("other");
    let mut app = App::launch(cx);
    let mut second = app.open_window(cx, Some("other"));
    let hub = second.shell.read_with(&second.vcx, |s, _| s.hub()).downgrade();
    app.window.update(&mut app.vcx, |_, window, _| window.remove_window()).expect("the window closes");
    second.wait_for("the first window to go", |second| count_windows(second) == 1);
    second.window.update(&mut second.vcx, |_, window, _| window.remove_window()).expect("the window closes");
    cx.run_until_parked();
    assert!(open_windows(&env).is_some_and(|f| f.windows.is_empty() && f.last() == Some(Some("other".to_string()))));
    assert!(window_profiles(cx).is_empty());
    assert!(hub.upgrade().is_some(), "the profile of the last window keeps its hub with no window open");

    cx.update(crate::app::reopen);
    cx.run_until_parked();
    assert_eq!(window_profiles(cx), [Some("other".to_string())]);
    let joined = cx.update(|cx| crate::windows::all(cx)[0].shell().map(|s| s.read(cx).hub().entity_id()));
    assert_eq!(joined, hub.upgrade().map(|h| h.entity_id()), "the new window joins the hub that stayed");
}

/// A start that finds no window in `windows.json` but the profile of the last one opens a window on it, with the
/// layout parked there.
#[gpui::test]
fn a_launch_after_the_last_window_closed_opens_that_profile_with_its_parked_layout(cx: &mut TestAppContext) {
    use crate::workspace::OpenWindows;
    let env = env();
    let other = env.profile("other");
    let file = OpenWindows::new(0, Vec::new()).with_last(Some(Some("other".into())));
    crate::guard::background(|| file.save_to(&env.home().windows_file())).expect("windows.json is written");
    let parked = saved_window(Some("other"), &["parked one"], (100., 80., 900., 600.)).workspace;
    crate::guard::background(|| parked.save_to(&crate::workspace::path(&other))).expect("workspace.json is written");
    let app = App::launch(cx);
    assert_eq!(window_profiles(cx), [Some("other".to_string())]);
    assert_eq!(app.shell.read_with(&app.vcx, |s, _| s.tab_names()), [Some("parked one".into())]);
}

/// A window that closes while others stay leaves its agents running and parks its layout; the next window on its
/// profile opens it once, and the one after opens a new tab.
#[gpui::test]
fn a_closed_window_is_parked_and_the_next_window_on_its_profile_picks_it_up_once(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    let mut app = App::launch(cx);
    app.wait_for("the untouched draft window in windows.json", |_| {
        open_windows(&env).is_some_and(|f| f.windows.len() == 1 && f.windows[0].profile.is_none())
    });
    let mut second = app.open_window(cx, Some("other"));
    let view = second.session();
    second.wait_for("the second window's draft", |second| second.vcx.read_entity(&view, |v, _| v.is_draft()));
    send(&mut second, "hi");
    wait_for_reply(&mut second, &view, "the reply", "hello from the fake");
    let id = env.agents_in(&other).remove(0).id;
    app.wait_for("the window in windows.json", |_| {
        open_windows(&env).is_some_and(|f| f.windows.iter().any(|w| w.workspace.sessions.contains_key(&id)))
    });

    second.window.update(&mut second.vcx, |_, window, _| window.remove_window()).expect("the window closes");
    app.wait_for("the layout to be parked", |_| parked(&other).is_some_and(|w| w.sessions.contains_key(&id)));
    app.wait_for("the window to leave windows.json", |_| open_windows(&env).is_some_and(|f| f.windows.len() == 1));
    assert_eq!(count_windows(&mut app), 1);
    assert_eq!(env.agents_in(&other).len(), 1, "closing a window leaves its agent running");

    let mut third = app.open_window(cx, Some("other"));
    third.wait_for("the parked tile", |third| shown_agents(third) == [id.clone()]);
    app.wait_for("the parked layout to be used up", |_| parked(&other).is_none());

    let mut fourth = app.open_window(cx, Some("other"));
    fourth.drain();
    assert!(shown_agents(&mut fourth).is_empty(), "the second window on the profile opens a new tab");
    assert_eq!(fourth.shell.read_with(&fourth.vcx, |s, _| s.tab_count()), 1);
}

/// Switching one window to another profile parks its layout under the profile it leaves and opens the other's;
/// the window beside it is not touched. Switching back picks the parked layout up.
#[gpui::test]
fn switching_a_windows_profile_leaves_the_other_windows_alone(cx: &mut TestAppContext) {
    let env = env();
    env.profile("other");
    let mut app = App::launch(cx);
    let mut second = app.open_window(cx, None);
    let (first_view, second_view) = (app.session(), second.session());
    second.wait_for("the second window's draft", |second| second.vcx.read_entity(&second_view, |v, _| v.is_draft()));
    send(&mut app, "hi");
    send(&mut second, "hi");
    app.wait_for("both replies", |app| {
        second.vcx.update(|window, cx| window.draw(cx).clear(cx));
        app.vcx.read_entity(&first_view, |v, _| v.transcript_text().contains("hello from the fake"))
            && second.vcx.read_entity(&second_view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let (mine, theirs) = (shown_agents(&mut app), shown_agents(&mut second));
    assert_eq!((mine.len(), theirs.len()), (1, 1));
    app.wait_for("both windows in windows.json", |_| {
        open_windows(&env).is_some_and(|f| {
            f.windows.len() == 2
                && f.windows[0].workspace.sessions.contains_key(&mine[0])
                && f.windows[1].workspace.sessions.contains_key(&theirs[0])
        })
    });

    let switch = |window: &mut App, to: Option<&str>| {
        let (shell, to) = (window.shell.clone(), to.map(str::to_string));
        window
            .window
            .update(&mut window.vcx, |_, w, cx| shell.update(cx, |s, cx| s.switch_profile(to, w, cx)))
            .expect("the window switches");
    };
    let profile = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.home().profile().map(str::to_string));
    switch(&mut second, Some("other"));
    second.wait_for("the switch", |second| profile(second).as_deref() == Some("other"));
    second.wait_for("a new tab on the other profile", |second| {
        second
            .shell
            .read_with(&second.vcx, |s, _| s.note_text().to_lowercase().starts_with("switched to profile other"))
    });
    assert!(shown_agents(&mut second).is_empty(), "the other profile has nothing parked: a new tab");
    app.wait_for("the old layout to be parked", |_| {
        parked(&env.home()).is_some_and(|w| w.sessions.contains_key(&theirs[0]))
    });
    assert_eq!(shown_agents(&mut app), mine, "the other window keeps its tile");
    assert_eq!(profile(&mut app), None);

    switch(&mut second, None);
    second.wait_for("the parked layout to come back", |second| shown_agents(second) == theirs);
    assert_eq!(shown_agents(&mut app), mine, "the other window still keeps its tile");
}

/// Next Window brings the window after the active one forward, and wraps from the last to the first.
#[gpui::test]
fn next_window_brings_the_following_window_forward_and_wraps(cx: &mut TestAppContext) {
    let _env = env();
    let mut first = App::launch(cx);
    let mut second = first.open_window(cx, None);
    let mut third = first.open_window(cx, None);
    third.press("ctrl-x 5 o");
    first.wait_for("the first window to come forward", |first| first.vcx.update(|window, _| window.is_window_active()));
    first.press("ctrl-x 5 o");
    second.wait_for("the second window to come forward", |second| {
        second.vcx.update(|window, _| window.is_window_active())
    });
}

#[gpui::test]
fn the_pr_panel_can_be_closed_without_a_pull_request(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("ctrl-x ctrl-p");
    app.click("pr-panel-close");
    assert!(app.bounds("pr-panel-close").is_none());
    app.press("ctrl-x ctrl-p");
    assert!(app.bounds("pr-panel-close").is_some());
}

/// A failing check from a local GitHub fixture reaches the real agent as a user message.
#[gpui::test]
fn the_pr_panel_sends_a_failing_check_to_the_agent_as_a_message(cx: &mut TestAppContext) {
    use crate::pr_panel::tests_github::{World, serve, snapshot_of};
    use crate::session::SessionEvent;
    use mu_front::github::{PrService, SessionPrInput};
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send_first_turn(&mut app, &view);
    let id = app.vcx.read_entity(&view, |v, _| v.agent_id().map(str::to_string)).expect("the attached agent's id");

    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let github = serve(world.clone());
    let client = mu_github::Client::with_api(mu_github::Token::new("tok").unwrap(), &github.url).unwrap();
    let service = PrService::fixed_with(client);
    // What the window tells the service of this agent (it works in no repository), so that it keeps the PR.
    let input = SessionPrInput { focused: true, ..Default::default() };
    service.set_prs(&id, input, vec![snapshot_of(&world, 214)]);
    app.shell.update_in(&mut app.vcx, |s, window, cx| s.use_prs(service, window, cx));

    view.update(&mut app.vcx, |_, cx| cx.emit(SessionEvent::TogglePr));
    app.wait_for("the panel to read the PR", |app| app.bounds("pr-send-check-0").is_some());
    app.click("pr-send-check-0");
    app.wait_for("the ask in the transcript", |app| {
        app.vcx.read_entity(&view, |v, _| {
            let said = v.transcript_text();
            said.contains("The check \"CI / build\" is failing on pull request #214")
                && said.contains("Log: https://ci/1")
        })
    });
}
