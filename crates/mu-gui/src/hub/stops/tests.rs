use super::*;
use gpui::{AppContext, Entity, TestAppContext};
use mu_base::config::MuNotify;
use mu_front::host::sessions::{Remote, SourceRow};

fn name() -> Name {
    ("far".into(), "r1".into())
}

fn hub(home: &Home, cx: &mut TestAppContext) -> Entity<Hub> {
    let home = home.clone();
    let hub = cx.new(|cx| Hub::new(home, MuNotify::default(), cx));
    hub.update(cx, |h, cx| h.load_stops(cx));
    cx.run_until_parked();
    hub
}

/// Queues `name()`, as if a poll ran so that none is started; that poll's result is `stale`.
async fn queue(hub: &Entity<Hub>, stale: Remote, cx: &mut TestAppContext) {
    let task = hub.update(cx, |h, cx| {
        h.polling = true;
        h.poll_asked = Some(Instant::now() - std::time::Duration::from_secs(1));
        h.queue_stop(name(), cx)
    });
    cx.run_until_parked();
    assert_eq!(task.await, Ok(()));
    poll(hub, stale, cx);
    hub.update(cx, |h, _| h.poll_asked = None);
}

fn poll(hub: &Entity<Hub>, remote: Remote, cx: &mut TestAppContext) {
    hub.update(cx, |h, cx| h.polled((Ok(Vec::new()), remote, None), cx));
    cx.run_until_parked();
}

fn pending(hub: &Entity<Hub>, cx: &mut TestAppContext) -> bool {
    hub.read_with(cx, |h, _| h.pending_stop(&name()))
}

/// A listing of `name()` whose stop runs `script`.
fn listed(script: Option<String>) -> Remote {
    let mut line = serde_json::json!({ "id": "r1", "host": "far" });
    if let Some(script) = script {
        line["stop"] = serde_json::json!(["/bin/sh", "-c", script]);
    }
    let (row, actions) = serde_json::from_value::<SourceRow>(line).unwrap().row("far");
    Remote { rows: vec![row], actions: [(name(), actions)].into(), ..Remote::default() }
}

fn gone() -> Remote {
    Remote { complete_hosts: ["far".to_string()].into(), ..Remote::default() }
}

#[gpui::test]
async fn an_unreadable_queue_refuses_a_stop_without_overwriting_other_requests(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let home = Home::at(dir.path());
    let path = file(&home);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "incomplete").unwrap();
    let hub = hub(&home, cx);
    let task = hub.update(cx, |h, cx| h.queue_stop(name(), cx));
    cx.run_until_parked();
    assert!(task.await.unwrap_err().contains("could not be read"));
    assert!(!pending(&hub, cx));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "incomplete");
}

#[gpui::test]
async fn an_offline_stop_survives_a_relaunch_and_runs_when_the_agent_is_listed(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let home = Home::at(dir.path());
    let runs = dir.path().join("runs");
    let first = hub(&home, cx);
    queue(&first, Remote::default(), cx).await;
    poll(&first, Remote::default(), cx);
    assert!(pending(&first, cx), "an unanswered remote confirms nothing");
    drop(first);
    cx.run_until_parked();

    let second = hub(&home, cx);
    assert!(pending(&second, cx));
    let mut other = listed(Some(format!("touch '{}'", runs.display())));
    other.rows[0].live.path = "r10.jsonl".into();
    poll(&second, other, cx);
    assert!(!runs.exists(), "a longer id with the same prefix is not the target");
    poll(&second, listed(Some(format!("echo x >> '{}'", runs.display()))), cx);
    assert_eq!(std::fs::read_to_string(&runs).unwrap(), "x\n");
    assert!(!pending(&second, cx));
    assert!(read(&file(&home)).unwrap().is_empty());
}

#[gpui::test]
async fn a_poll_older_than_the_request_confirms_nothing_but_a_later_complete_one_does(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let home = Home::at(dir.path());
    let hub = hub(&home, cx);
    queue(&hub, gone(), cx).await;
    assert!(pending(&hub, cx));
    poll(&hub, gone(), cx);
    assert!(!pending(&hub, cx));
    assert!(read(&file(&home)).unwrap().is_empty());
}

#[gpui::test]
async fn a_failed_or_missing_stop_stays_queued_and_says_why(cx: &mut TestAppContext) {
    let dir = mu_testutil::tmp();
    let home = Home::at(dir.path());
    let hub = hub(&home, cx);
    queue(&hub, Remote::default(), cx).await;
    queue(&hub, Remote::default(), cx).await;
    for (remote, why) in
        [(listed(None), "offers no stop"), (listed(Some("echo refused >&2; exit 1".into())), "refused")]
    {
        poll(&hub, remote, cx);
        assert!(pending(&hub, cx));
        let note = hub.read_with(cx, |h, _| h.stop_error().map(str::to_owned)).unwrap();
        assert!(note.contains(why), "{note}");
    }
    assert_eq!(read(&file(&home)).unwrap(), [name()].into(), "queued once");
}
