//! Quitting: the agents this app started are stopped with it, after asking when one of them is busy. Other
//! agents (started by a shell, or by another app) are left alone: the app did not start them.

use crate::launch::{self, AgentRow, Started};
use gpui::{App, PromptButton, PromptLevel, Window};
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

/// How long a quit waits for the agents to stop.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// The alert when `mu agent list` failed: no agent is stopped, and nothing is forgotten.
pub fn ask_unlisted(window: &mut Window, cx: &mut App, why: &str) -> gpui::Task<bool> {
    let answers = [PromptButton::ok("Quit Anyway"), PromptButton::cancel("Cancel")];
    let detail = format!(
        "The app could not list the agents, so it cannot tell which are running. None is stopped and none is forgotten: {why}"
    );
    let answer = window.prompt(PromptLevel::Warning, "Quit without stopping agents?", Some(&detail), &answers, cx);
    cx.spawn(async move |_| matches!(answer.await, Ok(0)))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// Agents the app started that are listed: stopped on quit.
    pub stop: Vec<String>,
    /// Agents the app started that are no longer listed (they exited): forgotten on quit.
    pub forget: Vec<String>,
    /// How many of `stop` are busy: a turn runs or a request waits, as the owner record says.
    pub busy: usize,
}

/// The plan over every agent the app started (`started.json`), not only the ones a tile shows: `live` is what
/// `mu agent list` lists now.
pub fn plan(started: &Started, live: &[AgentRow]) -> Plan {
    let stop: Vec<&AgentRow> = live.iter().filter(|a| started.contains(&a.id)).collect();
    let forget = started.ids().iter().filter(|id| !live.iter().any(|a| &a.id == *id)).cloned().collect();
    Plan {
        stop: stop.iter().map(|a| a.id.clone()).collect(),
        forget,
        busy: stop.iter().filter(|a| a.running || a.waiting).count(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    StopAndQuit,
    LeaveRunning,
    Cancel,
}

/// One profile's line of the quit alert: what quitting stops under it. `None` when it has nothing to stop.
pub fn summary(profile: Option<&str>, plan: &Plan) -> Option<String> {
    if plan.stop.is_empty() {
        return None;
    }
    let agents = |n: usize| crate::ux::copy::count(n, "agent", "agents");
    let busy = if plan.busy == 0 { String::new() } else { format!(", {} busy", plan.busy) };
    Some(format!("{}: {}{busy}", profile.unwrap_or("default"), agents(plan.stop.len())))
}

/// The quit alert, as GPUI's native prompt. NSAlert lays its buttons out right to left with the first one the
/// default, so the list runs trailing to leading: the primary button is trailing, Cancel leading (HIG alerts).
/// `lines` list what quitting stops under each open profile (see `summary`); they are shown when there are several.
pub fn ask(window: &mut Window, cx: &mut App, busy: usize, lines: &[String]) -> gpui::Task<Choice> {
    let answers =
        [PromptButton::ok("Stop Agents and Quit"), PromptButton::new("Leave Running"), PromptButton::cancel("Cancel")];
    let mut detail = if busy == 1 {
        "An agent is busy. Leave Running quits and keeps it going. Stop Agents and Quit ends the agents this app started."
    } else {
        "Some agents are busy. Leave Running quits and keeps them going. Stop Agents and Quit ends the agents this app started."
    }
    .to_string();
    if lines.len() > 1 {
        detail = format!("{detail}\n\n{}", lines.join("\n"));
    }
    let answer = window.prompt(PromptLevel::Warning, "Quit mu with agents running?", Some(&detail), &answers, cx);
    cx.spawn(async move |_| match answer.await {
        Ok(0) => Choice::StopAndQuit,
        Ok(1) => Choice::LeaveRunning,
        _ => Choice::Cancel,
    })
}

/// Starts the stop of every agent at once and waits up to `STOP_WAIT` for them to go. An agent leaves `started.json`
/// only once its `mu agent stop` has exited 0, which it does when the agent is gone; one that did not stop in time
/// stays listed, so the next start retries it (`mu agent stop` itself runs on, up to 15 s). Failures are returned,
/// and the rest are still tried: the app is quitting and has nowhere to show them, so the caller prints them.
pub fn stop_all(mu: &launch::Mu, started: &Path, ids: &[String]) -> Vec<String> {
    stop_all_with(
        mu,
        started,
        ids,
        |_, child| child.try_wait(),
        |deadline| {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
            true
        },
    )
}

fn stop_all_with(
    mu: &launch::Mu,
    started: &Path,
    ids: &[String],
    mut observe: impl FnMut(&str, &mut Child) -> std::io::Result<Option<ExitStatus>>,
    mut wait_for_next_poll: impl FnMut(Instant) -> bool,
) -> Vec<String> {
    let mut failed = Vec::new();
    let mut running = Vec::new();
    for agent in ids {
        // gate: allow(destructive-without-confirmed) runs only after the quit alert's Stop Agents and Quit answer
        match launch::stop_agent_spawned(mu, agent) {
            Ok(child) => running.push((agent, child)),
            Err(e) => failed.push(format!("{agent}: {e}")),
        }
    }
    let deadline = Instant::now() + STOP_WAIT;
    while !running.is_empty() {
        running.retain_mut(|(agent, child)| match observe(agent, child) {
            Ok(None) => true,
            Ok(Some(status)) if status.success() => {
                // gate: allow(destructive-without-confirmed) forgets an agent that has just stopped after the quit alert's answer
                if let Err(e) = Started::remove(started, agent) {
                    failed.push(format!("{agent}: cannot update {}: {e}", started.display()));
                }
                false
            }
            Ok(Some(status)) => {
                failed.push(format!("{agent}: `mu agent stop` failed: {status}"));
                false
            }
            Err(e) => {
                failed.push(format!("{agent}: {e}"));
                false
            }
        });
        if running.is_empty() || !wait_for_next_poll(deadline) {
            break;
        }
    }
    for (agent, _) in running {
        failed.push(format!(
            "{agent}: still running after {} ms; it stays listed and the next start stops it",
            STOP_WAIT.as_millis()
        ));
    }
    failed
}

#[cfg(test)]
pub(crate) fn stop_all_for_test(mu: &launch::Mu, started: &Path, ids: &[String], pending: Option<&str>) -> Vec<String> {
    let poll = std::cell::Cell::new(0);
    stop_all_with(
        mu,
        started,
        ids,
        |agent, child| {
            // Reap every fixture, but expose completion only on the second poll, except for the pending agent.
            let status = child.wait()?;
            assert!(status.success(), "fake stop of {agent} failed: {status}");
            Ok((poll.get() == 1 && Some(agent) != pending).then_some(status))
        },
        |_| match poll.replace(poll.get() + 1) {
            0 => true,
            1 => false,
            _ => panic!("polled after the stop deadline"),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, running: bool, waiting: bool) -> AgentRow {
        AgentRow {
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            id: id.into(),
            cwd: String::new(),
            started: 0,
            title: None,
            owner: None,
            client: None,
            clients: Vec::new(),
            running,
            waiting,
            locked: false,
        }
    }

    fn started(ids: &[&str]) -> Started {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("started.json");
        for id in ids {
            Started::add(&path, id).unwrap();
        }
        Started::load(&path)
    }

    #[test]
    fn busy_counts_a_running_turn_or_a_waiting_request_of_the_started_agents_only() {
        let live = [row("a", true, false), row("b", false, true), row("c", false, false), row("other", true, true)];
        let p = plan(&started(&["a", "b", "c"]), &live);
        assert_eq!((p.stop.len(), p.busy, p.forget.len()), (3, 2, 0));
    }

    #[test]
    fn an_agent_whose_stop_cannot_be_started_is_reported_and_kept() {
        let dir = mu_testutil::tmp();
        let file = dir.path().join("started.json");
        Started::add(&file, "a").unwrap();
        let missing = launch::Mu::with_bin(dir.path().join("no-such-mu"), &mu_common::paths::Home::from_env());
        let failed = stop_all(&missing, &file, &["a".into()]);
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].starts_with("a: cannot run "), "{failed:?}");
        assert!(Started::load(&file).contains("a"), "still listed, so the next quit tries again");
    }

    #[test]
    fn an_agent_is_forgotten_once_gone_and_one_that_ignores_the_stop_stays_listed() {
        let dir = mu_testutil::tmp();
        let mu = dir.path().join("mu");
        mu_testutil::write_executable(&mu, "#!/bin/sh\nexit 0\n");
        let file = dir.path().join("started.json");
        for id in ["a", "b"] {
            Started::add(&file, id).unwrap();
        }
        let mu = launch::Mu::with_bin(mu, &mu_common::paths::Home::from_env());
        let failed = stop_all_for_test(&mu, &file, &["a".into(), "b".into()], Some("b"));
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].starts_with("b: still running"), "{failed:?}");
        assert_eq!(Started::load(&file).ids(), ["b"], "a is gone, b stays for the next start");
    }
}
