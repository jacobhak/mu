use super::*;
use gpui::TestAppContext;

fn idle(id: &str) -> AgentRow {
    AgentRow {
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
    let source = ["/bin/sh", "-c", r#"echo '{"id":"r1","host":"far"}'"#].map(String::from).to_vec();
    hub.update(cx, |h, cx| h.configure(vec![source], MuNotify::default(), cx));
    (hub, published)
}

#[gpui::test]
fn a_restored_listing_is_published_apart_from_the_sources_and_the_recent_scan(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let (hub, published) = hub(&Home::at(dir.path()), cx);
    hub.update(cx, |h, cx| {
        h.seed(vec![idle("restored")]);
        h.poll(cx);
    });
    cx.run_until_parked();
    let published = published.borrow();
    assert_eq!(published.iter().filter(|p| **p == (true, false)).count(), 1, "{published:?}");
    assert_eq!(published.iter().filter(|p| **p == (false, true)).count(), 1, "{published:?}");
    assert_eq!(published.iter().filter(|p| **p == (false, false)).count(), 1, "{published:?}");
    hub.read_with(cx, |h, _| {
        assert_eq!(h.roster.local, [idle("restored")], "the listing was not made again");
        assert_eq!(h.roster.note, None);
        assert_eq!(h.roster.remote.len(), 1);
    });
}

#[gpui::test]
fn a_source_that_has_not_answered_does_not_hold_back_this_machines_agents(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let (hub, published) = hub(&Home::at(dir.path()), cx);
    hub.update(cx, |h, cx| {
        h.fetching = true;
        h.seed(vec![idle("restored")]);
        h.poll(cx);
    });
    cx.run_until_parked();
    assert!(published.borrow().contains(&(true, false)));
    hub.read_with(cx, |h, _| {
        assert_eq!(h.roster.local, [idle("restored")]);
        assert!(!h.polling, "the next local poll can start");
    });
}
