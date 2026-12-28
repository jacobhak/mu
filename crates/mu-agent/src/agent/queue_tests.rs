//! The command seam: steer, follow-up, cancel and stop, read by `drive` while a turn runs or by the
//! run loop between turns.

use super::*;
use crate::handle::AgentHandle;
use crate::testing::{assistant, call, drain};
use mu_testutil::block_on_local as run;
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;

fn queue(rx: UnboundedReceiver<Command>, inbox: &SharedInbox, events: EventTx) -> Queue {
    Queue {
        rx,
        inbox: inbox.clone(),
        backlog: Default::default(),
        jobs: None,
        events,
        live: Rc::new(Cell::new(Thinking::Off)),
        persistent: Rc::default(),
        perms: Rc::default(),
        reload: None,
        config_changes: None,
        lifecycle: Lifecycle::default(),
    }
}

fn texts(v: &[UserInput]) -> Vec<&str> {
    v.iter().map(|i| i.text.as_str()).collect()
}

#[test]
fn steer_and_follow_up_sent_mid_turn_are_reported_when_it_ends() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let inbox = new_inbox();
        tx.send(Command::Steer("s".into())).unwrap();
        tx.send(Command::FollowUp("f".into())).unwrap();
        let mut q = queue(rx, &inbox, etx);
        // The turn outlives the queued commands, so `drive` reads them while it runs.
        drive(crate::testing::long_turn(), &mut q).await;
        assert!(inbox.borrow().steer.is_empty() && inbox.borrow().follow_up.is_empty());
        let evs = drain(&mut erx);
        assert!(
            evs.iter().any(|e| matches!(e, AgentEvent::QueuedDropped(d) if texts(d) == ["s", "f"])),
            "what the turn did not take is reported, steer first"
        );
    });
}

#[test]
fn thinking_changes_are_published_during_a_turn_and_applied_afterwards() {
    run(async {
        let (mut a, mut events) = crate::testing::agent(vec![]);
        let (tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        q.live = a.model.live_thinking.clone();
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let observer = async {
            for level in [Thinking::High, Thinking::Low] {
                tx.send(Command::SetThinking(level)).unwrap();
                assert!(matches!(events.recv().await, Some(AgentEvent::ThinkingLevel(t)) if t == level));
                assert_eq!(a.snapshot().thinking, level.as_str());
            }
            done_tx.send(()).unwrap();
        };
        tokio::join!(
            drive(
                async {
                    let _ = done_rx.await;
                },
                &mut q
            ),
            observer
        );
        assert_eq!(q.live.get(), Thinking::Low);
        for level in [Thinking::High, Thinking::Low] {
            let cmd = q.backlog.pop_front().unwrap();
            assert!(matches!(cmd, Command::SetThinking(t) if t == level));
            assert!(a.command(cmd, &mut q).await);
        }
        assert_eq!(a.snapshot().thinking, "low");
    });
}

#[test]
fn rapid_thinking_cycles_follow_command_order_during_a_turn() {
    run(async {
        let (mut a, mut events) = crate::testing::agent(vec![]);
        let (tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        q.live = a.model.live_thinking.clone();
        q.live.set(Thinking::Off);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let observer = async {
            tx.send(Command::CycleThinking).unwrap();
            tx.send(Command::CycleThinking).unwrap();
            tx.send(Command::SetThinking(Thinking::High)).unwrap();
            tx.send(Command::CycleThinking).unwrap();
            let expected = [
                Thinking::Off.cycle(false),
                Thinking::Off.cycle(false).cycle(false),
                Thinking::High,
                Thinking::High.cycle(false),
            ];
            for level in expected {
                assert!(matches!(events.recv().await, Some(AgentEvent::ThinkingLevel(t)) if t == level));
            }
            done_tx.send(()).unwrap();
        };
        tokio::join!(
            drive(
                async {
                    let _ = done_rx.await;
                },
                &mut q
            ),
            observer
        );
        for level in [
            Thinking::Off.cycle(false),
            Thinking::Off.cycle(false).cycle(false),
            Thinking::High,
            Thinking::High.cycle(false),
        ] {
            let cmd = q.backlog.pop_front().unwrap();
            assert!(matches!(cmd, Command::SetThinking(t) if t == level));
            assert!(a.command(cmd, &mut q).await);
        }
        assert_eq!(a.snapshot().thinking, Thinking::High.cycle(false).as_str());
    });
}

#[test]
fn refresh_status_reads_git_and_emits_without_a_turn() {
    run(async {
        let dir = crate::testing::git_repo();
        let (mut a, mut events) = crate::testing::agent_in(vec![], Default::default(), Default::default(), dir.clone());
        let (_tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        assert!(a.command(Command::RefreshStatus, &mut q).await);
        assert!(
            drain(&mut events).iter().any(
                |event| matches!(event, AgentEvent::Status(s) if s.git.as_ref().is_some_and(|git| git.dirty == 1))
            )
        );
        assert!(a.messages.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn the_git_watcher_sends_a_changed_tree_with_no_command_and_no_turn() {
    run(async {
        let dir = crate::testing::git_repo();
        let (mut a, mut events) = crate::testing::agent_in(vec![], Default::default(), Default::default(), dir.clone());
        a.refresh_external().await;
        a.emit_status();
        drain(&mut events);
        a.watch_git(Duration::from_millis(20));
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        let seen = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match events.recv().await {
                    Some(AgentEvent::Status(s)) if s.git.as_ref().is_some_and(|g| g.dirty == 1) => break s,
                    Some(_) => {}
                    None => panic!("the event channel closed"),
                }
            }
        })
        .await
        .expect("the watcher reports the edit");
        assert_eq!(seen.model_id, a.snapshot().model_id, "the rest of the status is the last one sent");
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn a_finished_quota_fetch_reaches_the_status_with_no_reply() {
    use mu_base::events::{ProviderUsage, QuotaWindow};
    run(async {
        let (mut a, mut events) = crate::testing::agent(vec![]);
        a.model.model = mu_base::models::ModelSpec::gateway("anthropic/m", 200_000, 8192);
        a.costs.quota.borrow_mut().enabled = true;
        a.sync_model_state();
        a.emit_status();
        drain(&mut events);
        a.watch_quota();
        let window = QuotaWindow { label: "5h".into(), used_percent: 42.0, resets_in: Duration::from_secs(3600) };
        a.costs.quota.borrow_mut().deliver(ProviderUsage { provider: "anthropic".into(), windows: vec![window] });
        let seen = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match events.recv().await {
                    Some(AgentEvent::Status(s)) if s.usage.is_some() => break s,
                    Some(_) => {}
                    None => panic!("the event channel closed"),
                }
            }
        })
        .await
        .expect("the driver applies the fetch and reports it");
        assert_eq!(seen.usage.unwrap().windows[0].label, "5h");
    });
}

#[test]
fn persistent_is_kept_but_shown_as_max_on_a_model_without_it() {
    run(async {
        let (mut a, _events) = crate::testing::agent(vec![]);
        let mut spec = mu_base::models::ModelSpec::codex("gpt-6.3-astra");
        spec.thinking.efforts.push("persistent".into());
        a.model.model = spec.clone();
        a.sync_model_state();
        a.set_thinking(Thinking::Persistent);
        assert_eq!((a.snapshot().thinking.as_str(), a.snapshot().persistent), ("persistent", true));
        a.model.model = mu_base::models::ModelSpec::codex("gpt-6.2-astra");
        a.sync_model_state();
        assert_eq!((a.snapshot().thinking.as_str(), a.snapshot().persistent), ("max", false));
        a.model.model = spec;
        a.sync_model_state();
        assert_eq!(a.snapshot().thinking, "persistent");
    });
}

#[test]
fn an_antigravity_model_shows_the_windows_of_its_own_group() {
    use mu_base::events::{ProviderUsage, QuotaWindow};
    run(async {
        let (mut a, mut events) = crate::testing::agent(vec![]);
        a.model.model = mu_base::models::ModelSpec::antigravity("claude-opus-5-5-high");
        a.costs.quota.borrow_mut().enabled = true;
        a.sync_model_state();
        assert!(!a.costs.quota.borrow().is_paused(), "Antigravity reports its quota");
        a.emit_status();
        drain(&mut events);
        a.watch_quota();
        let window = QuotaWindow { label: "5h".into(), used_percent: 7.0, resets_in: Duration::from_secs(60) };
        a.costs.quota.borrow_mut().deliver(ProviderUsage { provider: "antigravity/3p".into(), windows: vec![window] });
        let seen = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match events.recv().await {
                    Some(AgentEvent::Status(s)) if s.usage.is_some() => break s,
                    Some(_) => {}
                    None => panic!("the event channel closed"),
                }
            }
        })
        .await
        .expect("the driver applies the fetch and reports it");
        assert_eq!(seen.usage.unwrap().provider, "antigravity/3p");
        a.model.model = mu_base::models::ModelSpec::antigravity("gemini-4-neon-low");
        assert!(a.snapshot().usage.is_none(), "the Gemini group has not been read");
    });
}

#[test]
fn compact_queues_in_the_inbox_during_a_turn() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (events, _erx) = unbounded_channel();
        let inbox = new_inbox();
        let mut q = queue(rx, &inbox, events);
        tx.send(Command::Compact(Some("focus".into()))).unwrap();
        drive(crate::testing::long_turn(), &mut q).await;
        assert_eq!(inbox.borrow().compact.as_ref(), Some(&Some("focus".into())));
    });
}

#[test]
fn set_model_queues_in_the_inbox_during_a_turn() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (events, _erx) = unbounded_channel();
        let inbox = new_inbox();
        let mut q = queue(rx, &inbox, events);
        tx.send(Command::SetModel("openai/first".into())).unwrap();
        tx.send(Command::SetModel("openai/second".into())).unwrap();
        tx.send(Command::SetContextLimit(true)).unwrap();
        tx.send(Command::SetModel("openai/third".into())).unwrap();
        drive(crate::testing::long_turn(), &mut q).await;
        assert!(matches!(inbox.borrow().model_changes.as_slice(),
            [ModelChange::Select(second), ModelChange::ContextLimit(true), ModelChange::Select(third)]
            if second == "openai/second" && third == "openai/third"));
        assert!(q.backlog.is_empty());
    });
}

#[test]
fn context_limit_during_standalone_work_is_saved_before_new_session() {
    run(async {
        let (mut a, _events) = crate::testing::agent(vec![]);
        assert!(a.ensure_session().await);
        let path = a.session.as_ref().unwrap().path.clone();
        let id = a.model.model.id.clone();
        let (tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        tx.send(Command::SetContextLimit(true)).unwrap();
        drive(crate::testing::long_turn(), &mut q).await;
        tx.send(Command::NewSession).unwrap();
        tx.send(Command::Exit).unwrap();
        a.run(q.rx).await;
        assert!(mu_session::session::format::load(&path).unwrap().max_context_models.contains(&id));
    });
}

#[test]
fn cancel_drops_a_queued_compact_but_keeps_other_backlog() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (events, mut erx) = unbounded_channel();
        let inbox = new_inbox();
        let mut q = queue(rx, &inbox, events);
        tx.send(Command::Compact(None)).unwrap();
        tx.send(Command::RefreshStatus).unwrap();
        tx.send(Command::Cancel).unwrap();
        drive(crate::testing::long_turn(), &mut q).await;
        assert!(matches!(q.backlog.pop_front(), Some(Command::RefreshStatus)));
        assert!(q.backlog.is_empty());
        assert!(inbox.borrow().cancel.is_cancelled());
        assert!(drain(&mut erx).iter().any(|e| matches!(e, AgentEvent::Notice(m) if m == "queued compaction dropped")));
    });
}

#[test]
fn idle_thinking_cycles_ignore_intervening_status_events() {
    run(async {
        let (mut a, mut events) = crate::testing::agent(vec![]);
        let (_tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        a.set_thinking(Thinking::Off);
        assert!(a.command(Command::CycleThinking, &mut q).await);
        assert!(a.command(Command::SetThinking(Thinking::High), &mut q).await);
        assert!(a.command(Command::CycleThinking, &mut q).await);
        let snapshots: Vec<_> = drain(&mut events)
            .into_iter()
            .filter_map(|event| match event {
                AgentEvent::Status(s) => Some(s.thinking),
                _ => None,
            })
            .collect();
        assert_eq!(
            snapshots,
            [Thinking::Off, Thinking::Off.cycle(false), Thinking::High, Thinking::High.cycle(false)]
                .map(|t| t.as_str().to_string())
        );
    });
}

#[test]
fn cancel_closes_an_open_plan_dialog_without_a_decision() {
    run(async {
        let (mut a, mut rx) = crate::testing::agent(vec![]);
        a.cwd = crate::testing::git_repo();
        let store = crate::testing::save_plan_in(&a.cwd, &["a.txt"]).await;
        let (tx, crx) = unbounded_channel();
        let inbox = a.ports.inbox.clone();
        let mut q = queue(crx, &inbox, a.ports.events.clone());
        // The reply stays alive while the dialog is open, so only Cancel can end it.
        let feeder = async {
            let mut reply = None;
            while let Some(e) = rx.recv().await {
                if let AgentEvent::Review { reply: r, .. } = e {
                    reply = Some(r);
                    tx.send(Command::Cancel).unwrap();
                    break;
                }
            }
            reply
        };
        let (ran, _reply) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(5), a.command(Command::OpenPlan("t".into()), &mut q)),
            feeder
        );
        assert!(ran.expect("the dialog closes on cancel"), "the run loop goes on");
        assert!(a.plan.mode.is_none());
        let (meta, _) = store.load("t").unwrap();
        assert_eq!(meta.status, mu_base::events::Status::Pending);
    });
}

/// Runs `prompt` on `a` and sends `interrupt` once an event matches `when`.
async fn interrupted(
    a: &mut Agent,
    rx: &mut UnboundedReceiver<AgentEvent>,
    prompt: UserInput,
    when: fn(&AgentEvent) -> bool,
    interrupt: Command,
) -> Vec<AgentEvent> {
    let (tx, crx) = unbounded_channel();
    let inbox = a.ports.inbox.clone();
    let mut q = queue(crx, &inbox, a.ports.events.clone());
    let feeder = async {
        let mut evs = Vec::new();
        let mut interrupt = Some(interrupt);
        while let Some(e) = rx.recv().await {
            if when(&e)
                && let Some(c) = interrupt.take()
            {
                tx.send(c).unwrap();
            }
            let end = matches!(e, AgentEvent::TurnEnd { .. });
            evs.push(e);
            if end {
                break;
            }
        }
        evs
    };
    let (_, mut evs) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(a.command(Command::Prompt(prompt), &mut q), feeder)
    })
    .await
    .expect("the interrupted turn ends");
    evs.extend(drain(rx));
    evs
}

fn stored_texts(a: &Agent) -> Vec<String> {
    let loaded = mu_session::session::format::load(&a.session.as_ref().unwrap().path).unwrap();
    loaded
        .messages
        .iter()
        .filter_map(|m| match m {
            Message::User { content, .. } | Message::Assistant { content, .. } => {
                Some(mu_base::message::text_of(content))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn withdrawing_an_unanswered_prompt_removes_the_turn_and_hands_the_prompt_back() {
    run(async {
        let reply = |t: &str| Ok(assistant(vec![Block::text(t)], StopReason::Stop));
        let (mut a, mut rx) = crate::testing::agent(vec![reply("r1")]);
        a.ports.providers.scripted_wait_for_cancel.set(true);
        a.title.requested = true;
        a.ensure_session().await;
        a.turn(Some("first".to_string().into())).await;
        drain(&mut rx);

        let image =
            mu_base::message::Image { data: "aGk=".into(), mime_type: "image/png".into(), ..Default::default() };
        let prompt = UserInput { text: "oops".into(), images: vec![image.clone()], ..Default::default() };
        let started = |e: &AgentEvent| matches!(e, AgentEvent::UserPrompt { .. });
        let evs = interrupted(&mut a, &mut rx, prompt, started, Command::Withdraw).await;

        let at = |f: fn(&AgentEvent) -> bool| evs.iter().position(f).unwrap();
        let withdrawn = at(|e| matches!(e, AgentEvent::Withdrawn));
        let end = at(|e| matches!(e, AgentEvent::TurnEnd { aborted: true }));
        let rewound = at(|e| matches!(e, AgentEvent::Rewound));
        assert!(withdrawn < end && end < rewound);
        assert!(
            evs[rewound..]
                .iter()
                .any(|e| matches!(e, AgentEvent::QueuePopped(p) if p.text == "oops" && p.images == [image.clone()]))
        );
        assert_eq!(a.messages.len(), 2);
        assert_eq!(stored_texts(&a), ["first", "r1"]);
        let raw = std::fs::read_to_string(&a.session.as_ref().unwrap().path).unwrap();
        assert!(!raw.contains("oops"));
        assert!(!a.retry_due(), "nothing is left to resend");

        a.ports.providers.scripted.borrow_mut().push_back(reply("r2"));
        a.turn(Some("again".to_string().into())).await;
        assert_eq!(stored_texts(&a), ["first", "r1", "again", "r2"]);
    });
}

#[test]
fn an_interrupt_after_output_keeps_the_turn() {
    run(async {
        let answer = assistant(vec![Block::text("working"), call("c1", "nope")], StopReason::ToolUse);
        let (mut a, mut rx) = crate::testing::agent(vec![Ok(answer)]);
        a.ports.providers.scripted_wait_for_cancel.set(true);
        a.title.requested = true;
        let done = |e: &AgentEvent| matches!(e, AgentEvent::ToolEnd { .. });
        let evs = interrupted(&mut a, &mut rx, "keep me".to_string().into(), done, Command::Withdraw).await;
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Withdrawn | AgentEvent::QueuePopped(_))));
        assert_eq!(stored_texts(&a), ["keep me", "working"]);
    });
}

#[test]
fn a_plain_cancel_keeps_an_unanswered_prompt() {
    run(async {
        let (mut a, mut rx) = crate::testing::agent(vec![]);
        a.ports.providers.scripted_wait_for_cancel.set(true);
        let started = |e: &AgentEvent| matches!(e, AgentEvent::UserPrompt { .. });
        let evs = interrupted(&mut a, &mut rx, "stays".to_string().into(), started, Command::Cancel).await;
        assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Withdrawn)));
        assert_eq!(stored_texts(&a), ["stays"]);
        assert!(a.retry_due());
    });
}

#[test]
fn stop_sets_the_flag_for_the_next_boundary() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (etx, _erx) = unbounded_channel();
        let inbox = new_inbox();
        tx.send(Command::Stop).unwrap();
        let mut q = queue(rx, &inbox, etx);
        drive(crate::testing::long_turn(), &mut q).await;
        assert!(inbox.borrow().stop);
    });
}

#[test]
fn pop_queue_takes_the_newest_steer_and_reports_the_rest() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let inbox = new_inbox();
        tx.send(Command::Steer("s".into())).unwrap();
        tx.send(Command::FollowUp("f".into())).unwrap();
        tx.send(Command::PopQueue).unwrap();
        let mut q = queue(rx, &inbox, etx);
        drive(crate::testing::long_turn(), &mut q).await;
        let evs = drain(&mut erx);
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::QueuePopped(p) if p.text == "s")));
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::QueuedDropped(d) if texts(d) == ["f"])));
    });
}

#[test]
fn take_newest_queued_uses_submission_order_across_lanes_and_returns_to_the_requester() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let inbox = new_inbox();
        tx.send(Command::FollowUp("oldest".into())).unwrap();
        tx.send(Command::Steer("steer".into())).unwrap();
        tx.send(Command::FollowUp("newest\nwith its full text".into()).with_origin(Some(5))).unwrap();
        tx.send(Command::TakeNewestQueued(9).with_origin(Some(7))).unwrap();
        drive(crate::testing::long_turn(), &mut queue(rx, &inbox, etx)).await;
        let evs = drain(&mut erx);
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::To { origin: 7, event }
            if matches!(event.as_ref(), AgentEvent::QueueTaken { id: 9, input: Some(p) } if p.text == "newest\nwith its full text"))));
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::QueuedDropped(d) if texts(d) == ["steer", "oldest"])));
    });
}

#[test]
fn a_shared_queue_hands_input_back_to_its_sender_and_a_pop_to_the_one_who_popped() {
    run(async {
        let (tx, rx) = unbounded_channel();
        let (etx, mut erx) = unbounded_channel();
        let inbox = new_inbox();
        let send = |origin, c: Command| tx.send(c.with_origin(Some(origin))).unwrap();
        send(1, Command::Steer("a".into()));
        send(2, Command::FollowUp("b".into()));
        send(1, Command::FollowUp("c".into()));
        send(2, Command::Steer("d".into()));
        send(3, Command::PopQueue);
        let mut q = queue(rx, &inbox, etx);
        drive(crate::testing::long_turn(), &mut q).await;
        let handed: Vec<(u64, Vec<String>)> = drain(&mut erx)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::To { origin, event } => match *event {
                    AgentEvent::QueuePopped(i) => Some((origin, vec![i.text])),
                    AgentEvent::QueuedDropped(v) => Some((origin, v.into_iter().map(|i| i.text).collect())),
                    _ => None,
                },
                e => {
                    assert!(!matches!(e, AgentEvent::QueuePopped(_) | AgentEvent::QueuedDropped(_)));
                    None
                }
            })
            .collect();
        // The pop takes the newest steer, sender 2's "d".
        let own = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(handed, [(3, own(&["d"])), (1, own(&["a", "c"])), (2, own(&["b"]))]);
    });
}

#[test]
fn an_idle_agent_answers_queue_and_rewind_commands_to_their_sender() {
    run(async {
        let (a, mut ev) = crate::testing::agent(vec![]);
        let (cmd, cmd_rx) = unbounded_channel();
        let task = tokio::task::spawn_local(a.run(cmd_rx));
        cmd.send(Command::Steer("x".into()).with_origin(Some(7))).unwrap();
        cmd.send(Command::ListRewind.with_origin(Some(8))).unwrap();
        cmd.send(Command::Exit).unwrap();
        task.await.unwrap();
        let mut got = Vec::new();
        while let Ok(e) = ev.try_recv() {
            if let AgentEvent::To { origin, event } = e {
                match *event {
                    AgentEvent::QueuedDropped(v) => got.push((origin, format!("dropped {}", texts(&v).join(",")))),
                    AgentEvent::RewindPoints(_) => got.push((origin, "points".into())),
                    _ => panic!("unexpected addressed event"),
                }
            }
        }
        assert_eq!(got, [(7, "dropped x".to_string()), (8, "points".to_string())]);
    });
}

#[test]
fn a_steer_sent_to_an_idle_agent_goes_back_to_the_composer() {
    run(async {
        let (a, ev) = crate::testing::agent(vec![]);
        let (cmd, cmd_rx) = unbounded_channel();
        let task = tokio::task::spawn_local(a.run(cmd_rx));
        let h = AgentHandle { cmd, ev, wake: None, task };
        h.steer("x");
        h.send(Command::Exit);
        let AgentHandle { mut ev, task, .. } = h;
        let mut evs = Vec::new();
        while let Some(e) = ev.recv().await {
            let exit = matches!(e, AgentEvent::Exit);
            evs.push(e);
            if exit {
                break;
            }
        }
        task.await.unwrap();
        let dropped = evs.iter().position(|e| matches!(e, AgentEvent::QueuedDropped(d) if texts(d) == ["x"]));
        let exit = evs.iter().position(|e| matches!(e, AgentEvent::Exit));
        assert!(dropped.is_some() && dropped < exit);
    });
}

/// Runs `cmd` on a fresh agent, sends Cancel once `started` matches an event, then Exit, and
/// returns the events up to Exit. Fails if the command ignores Cancel.
fn cancel_after(cmd: Command, started: fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
    run(async {
        let (a, mut ev) = crate::testing::agent(vec![]);
        let (tx, cmd_rx) = unbounded_channel();
        let task = tokio::task::spawn_local(a.run(cmd_rx));
        tx.send(cmd).unwrap();
        let mut evs = Vec::new();
        let collect = async {
            while let Some(e) = ev.recv().await {
                if started(&e) {
                    tx.send(Command::Cancel).unwrap();
                    tx.send(Command::Exit).unwrap();
                }
                let exit = matches!(e, AgentEvent::Exit);
                evs.push(e);
                if exit {
                    break;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(20), collect).await.expect("Cancel did not abort the command");
        task.await.unwrap();
        evs
    })
}

#[test]
fn cancel_aborts_a_running_user_bash() {
    let evs = cancel_after(
        Command::Bash { cmd: "sleep 600".into(), include: false },
        |e| matches!(e, AgentEvent::ToolStart { id, .. } if id == "user-bash"),
    );
    assert!(evs.iter().any(|e| matches!(e, AgentEvent::TurnEnd { aborted: true })));
}

#[test]
fn a_follow_up_that_starts_running_leaves_the_published_queue() {
    use crate::testing::assistant;
    use mu_base::message::{Block, StopReason};
    run(async {
        let (mut a, mut rx) = crate::testing::agent(vec![
            Ok(assistant(vec![Block::text("one")], StopReason::Stop)),
            Ok(assistant(vec![Block::text("two")], StopReason::Stop)),
        ]);
        a.ports.inbox.borrow_mut().follow_up.push_back("later".to_string().into());
        a.turn(Some("go".to_string().into())).await;
        let evs = drain(&mut rx);
        let published = evs.iter().position(|e| matches!(e, AgentEvent::Queue(q) if q.follow_up.is_empty()));
        let prompt = evs.iter().position(|e| matches!(e, AgentEvent::UserPrompt { text, .. } if text == "later"));
        assert!(published.is_some() && published < prompt, "the queue bar drops the follow-up before it runs");
    });
}

/// An urgent message cancels the call that is running and skips the rest of its reply, but the turn
/// goes on: the next request carries the message.
#[test]
fn interrupt_cancels_only_the_running_tool() {
    use crate::testing::assistant;
    use mu_base::message::{Block, StopReason};
    use serde_json::json;
    run(async {
        let dir = std::env::temp_dir().join(format!("mu-interrupt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let unwanted = dir.join("unwanted");
        let pidfile = dir.join("pid");
        let bash = |id: &str, command: String| Block::ToolCall {
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"command": command, "cwd": dir.clone()}),
        };
        let script = vec![
            Ok(assistant(
                vec![
                    bash("b1", format!("/bin/sh -c 'echo $$ > {}; exec /bin/sleep 100000'", pidfile.display())),
                    bash("b2", format!("touch '{}'", unwanted.display())),
                ],
                StopReason::ToolUse,
            )),
            Ok(assistant(vec![Block::text("handled stop")], StopReason::Stop)),
        ];
        let (mut a, mut ev) = crate::testing::agent(script);
        let (tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        let observer = async {
            while let Some(e) = ev.recv().await {
                if matches!(&e, AgentEvent::ToolStart { id, .. } if id == "b1") {
                    mu_testutil::pid_in(&pidfile).await;
                    tx.send(Command::Interrupt("stop".to_string().into())).unwrap();
                    break;
                }
            }
        };
        let ((), ()) = tokio::join!(drive(a.turn(Some("go".to_string().into())), &mut q), observer);
        mu_testutil::wait_gone(mu_testutil::pid_in(&pidfile).await).await;
        let r = crate::testing::results(&a);
        assert!(r[0].1.contains("[interrupted: a new message arrived"), "{:?}", r[0]);
        assert!(r[1].0 && r[1].1.contains("the user sent a new message"), "{:?}", r[1]);
        assert!(!unwanted.exists(), "the second call did not run");
        assert!(
            a.messages
                .iter()
                .any(|m| matches!(m, Message::User { content, .. } if mu_base::message::text_of(content) == "stop")),
            "the message reached the model"
        );
        assert!(a.ports.providers.scripted.borrow().is_empty(), "the turn went on to the next request");
        assert!(!a.ports.inbox.borrow().urgent, "taking the message clears the flag");
        let evs = drain(&mut ev);
        assert!(evs.iter().any(|e| matches!(e, AgentEvent::TurnEnd { aborted: false })), "the turn was not aborted");
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// One end-to-end case: a foreground command waits for its result, the user submits `mk()`, and the
/// command keeps running as a job while the new message is answered first.
fn interruptible_wait_case(cmd: fn() -> Command) {
    use crate::testing::assistant;
    use mu_base::message::{Block, StopReason};
    use serde_json::json;
    run(async {
        let dir = std::env::temp_dir().join(format!("mu-iw-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let release = dir.join("release");
        let unwanted = dir.join("unwanted");
        let wait = format!(
            "printf 'started\\n'; while [ ! -f '{}' ]; do sleep 0.02; done; printf 'finished\\n'",
            release.display()
        );
        let write = Block::ToolCall {
            id: "b3".into(),
            name: "write".into(),
            arguments: json!({"path": unwanted, "content": "unexpected"}),
        };
        let bash = |id: &str, command: String| Block::ToolCall {
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"command": command, "cwd": dir.clone()}),
        };
        let script = vec![
            Ok(assistant(vec![bash("b1", wait), bash("b2", "ls".into()), write], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("handled next")], StopReason::Stop)),
            Ok(assistant(vec![Block::text("job finished")], StopReason::Stop)),
        ];
        let (mut a, mut ev) = crate::testing::agent(script);
        a.enable_jobs();
        let (tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        q.jobs = a.tools.jobs.clone();
        let observer = async {
            while let Some(e) = ev.recv().await {
                if let AgentEvent::JobOutput { tail, .. } = &e
                    && tail.contains("started")
                {
                    tx.send(cmd()).unwrap();
                    break;
                }
            }
        };
        let ((), ()) = tokio::join!(drive(a.turn(Some("go".to_string().into())), &mut q), observer);
        let r = crate::testing::results(&a);
        assert!(!r[0].0 && r[0].1.contains("Command continues as background job bg_"), "{:?}", r[0]);
        assert!(r[1].0 && r[1].1.contains("the user sent a new message"), "{:?}", r[1]);
        assert!(r[2].0 && r[2].1.contains("the user sent a new message"), "{:?}", r[2]);
        assert!(!unwanted.exists(), "the write did not run");
        assert_eq!(
            a.messages
                .iter()
                .filter(|m| matches!(m, Message::User { content, .. } if mu_base::message::text_of(content) == "next"))
                .count(),
            1,
            "the new message is delivered once"
        );
        assert!(a.ports.providers.scripted.borrow().len() == 1, "the job had not finished yet");
        assert!(!a.messages.iter().any(
            |m| matches!(m, Message::User { content, .. } if mu_base::message::text_of(content).contains("finished"))
        ));

        std::fs::write(&release, "go").unwrap();
        let jobs = a.tools.jobs.clone().unwrap();
        mu_testutil::wait_until("the backgrounded command to finish", || jobs.has_undelivered()).await;
        a.turn(None).await;
        let notices: Vec<String> = a
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::User { content, .. } => Some(mu_base::message::text_of(content)),
                _ => None,
            })
            .filter(|t| t.contains("finished"))
            .collect();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("<system-notice>"));
        let timings: Vec<_> = crate::testing::drain(&mut ev)
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::Timing(timing @ mu_base::events::Timing::Job { .. }) => Some(timing),
                _ => None,
            })
            .collect();
        let [mu_base::events::Timing::Job { name, started_ms, .. }] = timings.as_slice() else {
            panic!("expected one background job timing, got {timings:?}");
        };
        let snapshot = jobs.snapshot();
        assert_eq!(name, &snapshot[0].name);
        let since_epoch = snapshot[0].started.duration_since(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(*started_ms as u128, since_epoch.as_millis());
        let file = std::fs::read_to_string(&a.session.as_ref().unwrap().path).unwrap();
        let entries: Vec<serde_json::Value> = file.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let saved: Vec<_> = entries
            .windows(2)
            .filter(|pair| pair[1]["customType"] == "muTiming" && pair[1]["data"].get("Job").is_some())
            .collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0][1]["data"], serde_json::to_value(&timings[0]).unwrap());
        assert!(saved[0][0]["message"].to_string().contains("<system-notice>"));
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn interruptible_wait_prompt_backgrounds_foreground_command() {
    for cmd in [
        (|| Command::Steer("next".to_string().into())) as fn() -> Command,
        || Command::FollowUp("next".to_string().into()),
        || Command::Prompt("next".to_string().into()),
    ] {
        interruptible_wait_case(cmd);
    }
}

/// The model waits on a running job; a prompt releases the wait, the job keeps running, and the
/// wait tool itself reports only its summary.
#[test]
fn interruptible_wait_on_a_job_is_released_by_input_and_ends_cleanly() {
    use crate::testing::assistant;
    use mu_base::message::{Block, StopReason};
    use mu_tools::tools::subagent::BackgroundResult;
    use serde_json::json;
    run(async {
        let script = vec![
            Ok(assistant(
                vec![Block::ToolCall { id: "w".into(), name: "wait".into(), arguments: json!({}) }],
                StopReason::ToolUse,
            )),
            Ok(assistant(vec![Block::text("handled next")], StopReason::Stop)),
            Ok(assistant(vec![Block::text("job done")], StopReason::Stop)),
        ];
        let (mut a, mut ev) = crate::testing::agent(script);
        a.enable_jobs();
        let jobs = a.tools.jobs.clone().unwrap();
        let (release, gate) = tokio::sync::oneshot::channel::<()>();
        jobs.spawn_bash("gated".into(), std::env::temp_dir(), move |_cancel, _sink| async move {
            let _ = gate.await;
            BackgroundResult { ok: true, text: "finished".into(), note: "exit 0".into(), meta: None }
        });
        let (tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        q.jobs = a.tools.jobs.clone();
        // Queued as steering right away: the guard is registered just before the call, so this
        // reaches it even if `wait` starts a moment later.
        let observer = async {
            while let Some(e) = ev.recv().await {
                if matches!(&e, AgentEvent::ToolStart { name, .. } if name == "wait") {
                    tx.send(Command::Steer("next".to_string().into())).unwrap();
                    break;
                }
            }
        };
        let joined = tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(drive(a.turn(Some("go".to_string().into())), &mut q), observer)
        });
        joined.await.expect("the queued steering released the wait");
        let r = crate::testing::results(&a);
        assert!(!r[0].0 && r[0].1.contains("Waiting stopped for your new prompt"), "{:?}", r[0]);
        assert!(!r[0].1.contains("finished"), "the wait does not carry the job's result: {:?}", r[0]);
        assert_eq!(
            a.messages
                .iter()
                .filter(|m| matches!(m, Message::User { content, .. } if mu_base::message::text_of(content) == "next"))
                .count(),
            1,
            "the message is delivered once"
        );
        assert!(!jobs.interrupt_wait(), "the guard is dropped after the call");

        release.send(()).unwrap();
        mu_testutil::wait_until("the job to finish", || jobs.has_undelivered()).await;
        a.turn(None).await;
        let notices: Vec<String> = a
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::User { content, .. } => Some(mu_base::message::text_of(content)),
                _ => None,
            })
            .filter(|t| t.contains("finished"))
            .collect();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("<system-notice>"));
        assert!(a.ports.providers.scripted.borrow().is_empty());
    });
}

/// Input already queued when the wait is registered steers at once instead of waiting for the job.
#[test]
fn input_queued_before_a_wait_is_registered_relaunches_nothing_and_steers() {
    use crate::testing::assistant;
    use mu_base::message::{Block, StopReason};
    use mu_tools::tools::subagent::BackgroundResult;
    use serde_json::json;
    run(async {
        let script = vec![
            Ok(assistant(
                vec![Block::ToolCall { id: "w".into(), name: "wait".into(), arguments: json!({}) }],
                StopReason::ToolUse,
            )),
            Ok(assistant(vec![Block::text("handled early")], StopReason::Stop)),
        ];
        let (mut a, _ev) = crate::testing::agent(script);
        a.enable_jobs();
        let jobs = a.tools.jobs.clone().unwrap();
        jobs.spawn_bash("never ends".into(), std::env::temp_dir(), |cancel, _| async move {
            cancel.cancelled().await;
            BackgroundResult { ok: false, text: String::new(), note: "cancelled".into(), meta: None }
        });
        a.ports.inbox.borrow_mut().steer.push_back("early".into());
        a.ports.inbox.borrow_mut().follow_up.push_back("later".into());
        let (_tx, rx) = unbounded_channel();
        let mut q = queue(rx, &a.ports.inbox, a.ports.events.clone());
        q.jobs = a.tools.jobs.clone();
        let turn = tokio::time::timeout(Duration::from_secs(20), drive(a.turn(Some("go".to_string().into())), &mut q));
        turn.await.expect("the queued steering released the wait");
        let r = crate::testing::results(&a);
        assert!(!r[0].0 && r[0].1.contains("Waiting stopped for your new prompt"), "{:?}", r[0]);
        let delivered: Vec<String> = a
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::User { content, .. } => Some(mu_base::message::text_of(content)),
                _ => None,
            })
            .filter(|t| t == "early" || t == "later")
            .collect();
        assert_eq!(delivered, ["early", "later"], "queued input is steered, steering first");
        assert_eq!(jobs.running(), 1, "the job was never restarted or killed");
        jobs.kill(None);
    });
}

#[test]
fn handle_methods_send_the_matching_commands() {
    run(async {
        let (cmd, mut crx) = unbounded_channel();
        let (_etx, ev) = unbounded_channel();
        let task = tokio::task::spawn_local(async {});
        let h = AgentHandle { cmd, ev, wake: None, task };
        h.steer("a");
        h.follow_up("b");
        h.cancel();
        h.stop();
        assert!(matches!(crx.try_recv(), Ok(Command::Steer(i)) if i.text == "a"));
        assert!(matches!(crx.try_recv(), Ok(Command::FollowUp(i)) if i.text == "b"));
        assert!(matches!(crx.try_recv(), Ok(Command::Cancel)));
        assert!(matches!(crx.try_recv(), Ok(Command::Stop)));
    });
}
