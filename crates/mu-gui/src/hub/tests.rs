use super::*;
use gpui::TestAppContext;

fn idle(id: &str) -> AgentRow {
    AgentRow {
        modified: None,
        first_prompt: None,
        repo: None,
        prs: Vec::new(),
        id: id.into(),
        cwd: "/work".into(),
        started: 1,
        title: None,
        owner: None,
        client: None,
        clients: Vec::new(),
        running: false,
        waiting: false,
        locked: false,
    }
}

type Published = std::rc::Rc<std::cell::RefCell<Vec<(bool, bool)>>>;

/// A hub with one source, and which parts each of its publications brought: (local, remote).
fn hub(home: &Home, cx: &mut TestAppContext) -> (Entity<Hub>, Published) {
    let home = home.clone();
    let hub = cx.new(|cx| Hub::new(home, MuNotify::default(), cx));
    let published = Published::default();
    let seen = published.clone();
    cx.update(|cx| {
        cx.subscribe(&hub, move |_, ev: &HubEvent, _| {
            if let HubEvent::Polled { local, remote } = ev {
                seen.borrow_mut().push((local.is_some(), remote.is_some()));
            }
        })
        .detach();
    });
    (hub, published)
}

#[gpui::test]
fn a_restored_window_and_a_second_window_share_one_watch_without_scanning_recent(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let (hub, published) = hub(&Home::at(dir.path()), cx);
    let (refresh, mut asked) = mpsc::channel(1);
    let (changes, updates) = mpsc::channel(1);
    let stream = Local { refresh, updates };
    hub.update(cx, |h, cx| h.start(Some((stream, Ok(vec![idle("restored")]))), cx));
    cx.run_until_parked();
    hub.update(cx, |h, cx| h.start(None, cx));
    cx.run_until_parked();
    assert!(matches!(asked.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
    assert_eq!(published.borrow().iter().filter(|p| p.0).count(), 1);
    assert_eq!(hub.read_with(cx, |h, _| h.roster.local.clone()), [idle("restored")]);
    let change = local::Change { reset: false, removed: vec!["restored".into()], upsert: vec![idle("new")] };
    changes.try_send((Instant::now(), Ok(change))).unwrap();
    cx.run_until_parked();
    hub.read_with(cx, |h, _| {
        assert_eq!(h.roster.local, [idle("new")]);
        assert!(h.scanned.is_none(), "no window shows the list, so nothing is read");
    });
    let weak = hub.downgrade();
    cx.update(|_| drop(hub));
    cx.run_until_parked();
    assert!(weak.upgrade().is_none());
    assert!(changes.is_closed());
}

#[test]
fn a_queued_local_delta_does_not_confirm_a_missing_agent_before_the_refresh_reply() {
    use crate::binding::{Act, Binding, Phase, Seen, Target};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex, split};

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let (app, child) = duplex(1024);
            let (app_out, app_in) = split(app);
            let (child_in, mut child_out) = split(child);
            let mut commands = BufReader::new(child_in).lines();
            let (refresh, mut requests) = mpsc::channel(1);
            let (tx, mut updates) = mpsc::channel(1);
            let started = Instant::now();
            let task = tokio::spawn(async move {
                let mut delay = 1;
                local::follow(app_in, BufReader::new(app_out), started, &mut requests, &tx, &mut delay).await
            });
            let mut binding = Binding::new(Target::Local { id: "missing".into() });
            binding.observe(Phase::Live, Seen::Listed { ours: Some(true) }, started, started);
            let mut rows = Vec::new();
            child_out.write_all(concat!(
                r#"{"reset":true,"upsert":[{"id":"other","cwd":"/work","started":1,"clients":[],"running":false,"waiting":false,"locked":false}],"removed":[]}"#,
                "\n"
            ).as_bytes()).await.unwrap();
            let (asked, initial) = updates.recv().await.unwrap();
            initial.unwrap().apply(&mut rows);
            assert_eq!(rows, [idle("other")]);
            assert_eq!(binding.observe(Phase::Live, Seen::Absent, asked, Instant::now()), Act::Keep);

            let requested = Instant::now();
            refresh.send(()).await.unwrap();
            assert_eq!(commands.next_line().await.unwrap().as_deref(), Some("refresh"));
            child_out.write_all(b"{\"reset\":false,\"upsert\":[],\"removed\":[\"other\"]}\n").await.unwrap();
            let (unsolicited, delta) = updates.recv().await.unwrap();
            delta.unwrap().apply(&mut rows);
            assert!(rows.is_empty());
            assert_eq!(unsolicited, asked);
            assert_eq!(binding.observe(Phase::Live, Seen::Absent, unsolicited, Instant::now()), Act::Keep);

            child_out.write_all(b"{\"reset\":false,\"upsert\":[],\"removed\":[],\"refresh\":true}\n").await.unwrap();
            let (confirmed, reply) = updates.recv().await.unwrap();
            reply.unwrap().apply(&mut rows);
            assert!(confirmed >= requested);
            assert_eq!(binding.observe(Phase::Live, Seen::Absent, confirmed, Instant::now()), Act::Gone);
            drop(refresh);
            task.await.unwrap().unwrap();
        })
        .await
        .expect("local watch should finish within the deadline");
    });
}

#[gpui::test]
fn a_source_that_has_not_answered_does_not_hold_back_this_machines_agents(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let (hub, published) = hub(&Home::at(dir.path()), cx);
    hub.update(cx, |h, cx| {
        h.configure(vec![vec!["pending".into()]], MuNotify::default(), cx);
        let change = local::Change { reset: true, upsert: vec![idle("restored")], removed: vec![] };
        h.receive_local(Instant::now(), Ok(change), cx);
    });
    cx.run_until_parked();
    assert!(published.borrow().contains(&(true, false)));
    assert_eq!(hub.read_with(cx, |h, _| h.roster.local.clone()), [idle("restored")]);
}
