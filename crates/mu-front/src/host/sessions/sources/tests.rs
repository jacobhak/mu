use super::*;

const WAIT: Duration = Duration::from_secs(5);

fn fixture(dir: &Path, name: &str, body: &str) -> Vec<String> {
    let path = dir.join(name);
    mu_testutil::write_executable(&path, format!("#!/bin/sh\nset -eu\n{body}\n"));
    let mut argv = vec![path.to_string_lossy().into_owned()];
    if name == "mu" {
        argv.extend(["remote".into(), "rows".into()]);
    }
    argv
}

fn follow(sources: Vec<Vec<String>>) -> (mpsc::Sender<()>, mpsc::Receiver<Publication>, tokio::task::JoinHandle<()>) {
    let (refresh, requests) = mpsc::channel(1);
    let (out, updates) = mpsc::channel(8);
    let task = tokio::spawn(follow_sources(Home::from_env(), sources, requests, out));
    (refresh, updates, task)
}

async fn update(rx: &mut mpsc::Receiver<Publication>) -> Publication {
    timeout(WAIT, rx.recv()).await.expect("source should report within deadline").expect("source follower stopped")
}

fn ids(remote: &Remote) -> Vec<String> {
    remote.rows.iter().map(|row| row.agent_id()).collect()
}

fn only(host: &str) -> HashSet<String> {
    HashSet::from([host.to_string()])
}

async fn end(task: tokio::task::JoinHandle<()>) {
    timeout(WAIT, task).await.expect("source follower should stop within deadline").expect("source follower panicked");
}

#[tokio::test]
async fn only_acknowledgements_advance_evidence_for_the_named_remote() {
    let dir = mu_testutil::tmp();
    let argv = fixture(
        dir.path(),
        "mu",
        r#"
[ "$MU_SOURCES_WATCH" = 1 ] && [ "$1" = remote ] && [ "$2" = rows ]
[ ! -e "$0.started" ]
: > "$0.started"
printf '%s\n' '{"watch":1,"remote":"a","reset":true,"upsert":[{"host":"a","id":"one","title":"before"},{"host":"a","id":"two"},{"host":"a","id":"three"}],"removed":[],"target":{"remote":"a","list_complete":true,"new":["new-a"]}}'
printf '%s\n' '{"watch":1,"remote":"b","reset":true,"upsert":[{"host":"b","id":"other"}],"removed":[],"target":{"remote":"b","list_complete":true,"host":["host-b"]}}'
IFS= read -r request
[ "$request" = refresh ]
printf '%s\n' '{"watch":1,"remote":"a","reset":false,"upsert":[{"host":"a","id":"one","title":"after"},{"host":"a","id":"four"}],"removed":["two"],"target":{"remote":"a","list_complete":true,"new":["new-a"]}}'
printf '%s\n' '{"watch":1,"remote":"a","reset":false,"upsert":[],"removed":[],"refresh":true,"target":{"remote":"a","list_complete":true,"new":["new-a"]}}'
printf '%s\n' '{"watch":1,"remote":"b","reset":false,"upsert":[],"removed":["other"],"target":{"remote":"b","list_complete":true,"host":["host-b"]}}'
printf '%s\n' '{"watch":1,"remote":"b","reset":true,"upsert":[],"removed":[],"target":{"remote":"b","list_failed":true}}'
# c was not yet known when the request went out, but its explicit reply belongs to this round.
printf '%s\n' '{"watch":1,"remote":"c","reset":true,"upsert":[],"removed":[],"refresh":true,"target":{"remote":"c","list_complete":true}}'
printf '%s\n' '{"watch":1,"refresh":true}'
IFS= read -r request
[ "$request" = refresh ]
printf '%s\n' '{"watch":1,"remote":"a","reset":false,"upsert":[],"removed":[],"refresh":true,"target":{"remote":"a","list_complete":true,"new":["new-a"]}}'
# Hold the last in-flight write until shutdown so it cannot win the race with the reader closing.
if ! IFS= read -r request; then
    printf '%131072s%s\n' '' '{"watch":1,"refresh":true}'
    : > "$0.eof"
fi
"#,
    );
    let (refresh, mut out, task) = follow(vec![argv]);
    let (first_asked, first, fresh) = update(&mut out).await;
    assert_eq!(ids(&first), ["one", "two", "three"]);
    assert_eq!(fresh, only("a"));
    let (second_asked, both, fresh) = update(&mut out).await;
    assert_eq!(ids(&both), ["one", "two", "three", "other"]);
    assert_eq!(fresh, only("b"));

    tokio::time::pause();
    tokio::time::advance(MAX_DELAY * 2).await;
    assert!(matches!(out.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
    tokio::time::resume();
    let requested = Instant::now();
    refresh.send(()).await.expect("refresh channel");
    let (asked, delta, fresh) = update(&mut out).await;
    assert_eq!(asked, first_asked, "the queued delta is not independent evidence");
    assert_eq!(fresh, only("a"));
    assert_eq!(ids(&delta), ["one", "three", "four", "other"]);
    assert_eq!(delta.rows[0].title.as_deref(), Some("after"));
    assert_eq!(delta.targets["a"], ["new-a"]);
    assert!(delta.host_commands.contains_key("b"));
    assert!(delta.complete_hosts.contains("b"), "cached completeness can be shown but is not fresh");
    let (acked, _, fresh) = update(&mut out).await;
    assert!(acked >= requested);
    assert_eq!(fresh, only("a"));
    let (asked, delta, fresh) = update(&mut out).await;
    assert_eq!(asked, second_asked, "a's reply does not advance b's evidence");
    assert_eq!(fresh, only("b"));
    assert_eq!(ids(&delta), ["one", "three", "four"]);
    let (_, withdrawn, fresh) = update(&mut out).await;
    assert!(fresh.is_empty());
    assert!(!withdrawn.host_commands.contains_key("b"));
    let (asked, _, fresh) = update(&mut out).await;
    assert_eq!(asked, acked);
    assert_eq!(fresh, only("c"));

    let requested = Instant::now();
    refresh.send(()).await.expect("refresh channel");
    let (asked, _, fresh) = update(&mut out).await;
    assert!(asked >= requested);
    assert_eq!(fresh, only("a"));
    drop(refresh);
    end(task).await;
    assert!(dir.path().join("mu.eof").exists(), "watch child is allowed to stop on EOF");
}

#[tokio::test]
async fn failed_remote_hides_rows_and_capabilities_until_recovered_then_malformed_delta_fails_closed() {
    let dir = mu_testutil::tmp();
    let argv = fixture(
        dir.path(),
        "mu",
        r#"
printf '%s\n' '{"watch":1,"remote":"far","reset":false,"upsert":[],"removed":[],"target":{"remote":"far","list_failed":true}}'
IFS= read -r request
printf '%s\n' '{"watch":1,"remote":"far","reset":true,"upsert":[{"host":"far","id":"one"}],"removed":[],"refresh":true,"target":{"remote":"far","list_complete":true,"new":["new"]}}' '{"watch":1,"refresh":true}'
IFS= read -r request
printf '%s\n' '{"watch":1,"remote":"far","reset":false,"upsert":[],"removed":[],"refresh":true,"target":{"remote":"far","list_failed":true}}' '{"watch":1,"refresh":true}'
IFS= read -r request
printf '%s\n' '{"watch":1,"remote":"far","reset":false,"upsert":[],"removed":[],"target":{"remote":"far","list_complete":true,"new":["new"]}}'
printf '%s\n' '{"watch":1,"remote":"far","reset":false,"upsert":[],"removed":[],"refresh":true,"target":{"remote":"far","list_complete":true,"new":["new"]}}' '{"watch":1,"refresh":true}'
IFS= read -r request
printf '%s\n' '{"watch":1,"remote":"far","reset":true,"upsert":[],"removed":[],"target":{"remote":"far","list_failed":true}}' '{"watch":1,"refresh":true}'
IFS= read -r request
printf '%s\n' '{"watch":1,"remote":"far","reset":false,"upsert":[{"host":"elsewhere","id":"two"}],"removed":[],"target":{"remote":"far","list_complete":true}}'
IFS= read -r request || :
"#,
    );
    let (refresh, mut out, task) = follow(vec![argv.clone()]);
    let (_, first, fresh) = update(&mut out).await;
    assert!(fresh.is_empty());
    assert_eq!(first.sources[&argv].as_ref().expect("recognized watch source").failed_hosts, only("far"));
    refresh.send(()).await.expect("refresh channel");
    let (listed_at, listed, fresh) = update(&mut out).await;
    assert_eq!(ids(&listed), ["one"]);
    assert_eq!(fresh, only("far"));
    refresh.send(()).await.expect("refresh channel");
    let (_, failed, fresh) = update(&mut out).await;
    assert!(
        failed.rows.is_empty() && failed.targets.is_empty() && failed.complete_hosts.is_empty() && fresh.is_empty()
    );
    assert_eq!(failed.sources[&argv].as_ref().expect("recognized watch source").failed_hosts, only("far"));
    refresh.send(()).await.expect("refresh channel");
    let (recovered_at, recovered, fresh) = update(&mut out).await;
    assert_eq!(ids(&recovered), ["one"]);
    assert_eq!(fresh, only("far"));
    assert_eq!(recovered_at, listed_at, "a failed acknowledgement is not fresh listing evidence");
    let (confirmed_at, _, fresh) = update(&mut out).await;
    assert!(confirmed_at > recovered_at);
    assert_eq!(fresh, only("far"));
    refresh.send(()).await.expect("refresh channel");
    let (_, withdrawn, fresh) = update(&mut out).await;
    assert!(withdrawn.sources[&argv].as_ref().unwrap().failed_hosts.is_empty());
    assert!(
        withdrawn.rows.is_empty()
            && withdrawn.targets.is_empty()
            && withdrawn.complete_hosts.is_empty()
            && fresh.is_empty()
    );
    refresh.send(()).await.expect("refresh channel");
    let (_, malformed, fresh) = update(&mut out).await;
    assert!(malformed.sources[&argv].is_none());
    assert!(malformed.rows.is_empty() && malformed.complete_hosts.is_empty() && fresh.is_empty());
    drop(out);
    end(task).await;
}

#[tokio::test]
async fn legacy_rows_and_other_sources_are_independent_and_an_action_wakes_their_backoff() {
    let dir = mu_testutil::tmp();
    let legacy = fixture(
        dir.path(),
        "mu",
        r#"
if [ -e "$0.started" ]; then
    [ -z "${MU_SOURCES_WATCH-}" ]
else
    [ "$MU_SOURCES_WATCH" = 1 ]
    : > "$0.started"
fi
printf '%s\n' '{"remote":"far","list_complete":true}' '{"host":"far","id":"old"}'
"#,
    );
    let ordinary = fixture(
        dir.path(),
        "ordinary",
        r#"
[ -z "${MU_SOURCES_WATCH-}" ]
if IFS= read -r line; then exit 1; fi
if [ ! -e "$0.started" ]; then
    : > "$0.started"
    printf '%s\n' '{"id":"first","host":"custom"}'
else
    printf '%s\n' '{"id":"again","host":"custom"}'
fi
"#,
    );
    let (refresh, mut out, task) = follow(vec![ordinary, legacy]);
    let (_, _, first) = update(&mut out).await;
    let (_, both, second) = update(&mut out).await;
    assert!(first != second, "publishing one source does not mark the other fresh");
    assert_eq!(ids(&both), ["first", "old"], "rows follow configuration order, not command completion order");

    tokio::time::pause();
    tokio::time::advance(FIRST_DELAY / 2).await;
    assert!(matches!(out.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
    let requested = Instant::now();
    refresh.try_send(()).expect("refresh channel");
    tokio::time::resume();
    let mut changed = false;
    for _ in 0..2 {
        let (asked, remote, fresh) = update(&mut out).await;
        assert!(asked >= requested);
        if fresh == only("custom") {
            assert_eq!(ids(&remote), ["again", "old"]);
            changed = true;
        } else {
            assert_eq!(fresh, only("far"));
        }
    }
    assert!(changed);
    drop(refresh);
    end(task).await;
}

#[tokio::test]
async fn an_oversized_listing_does_not_publish_a_complete_marker_from_its_prefix() {
    let dir = mu_testutil::tmp();
    let argv = fixture(
        dir.path(),
        "ordinary",
        &format!(
            r#"
printf '%s\n' '{{"remote":"far","list_complete":true}}'
dd if=/dev/zero bs=1024 count={} 2>/dev/null | tr '\000' ' '
"#,
            MAX_SOURCE_BYTES / 1024 + 1
        ),
    );
    let (refresh, mut out, task) = follow(vec![argv.clone()]);
    let (_, remote, fresh) = update(&mut out).await;
    assert!(remote.sources[&argv].is_none());
    assert!(remote.complete_hosts.is_empty() && fresh.is_empty());
    drop(refresh);
    end(task).await;
}
