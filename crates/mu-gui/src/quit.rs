//! Quitting: the agents this app started are stopped with it, after asking when one of them is busy. Other
//! agents (started by a shell, or by another app) are left alone: the app did not start them.

use crate::launch::{self, AgentRow, Started};
use gpui::{App, PromptButton, PromptLevel, Window};
use std::path::Path;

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

/// The quit alert, as GPUI's native prompt. NSAlert lays its buttons out right to left with the first one the
/// default, so the list runs trailing to leading: the primary button is trailing, Cancel leading (HIG alerts).
pub fn ask(window: &mut Window, cx: &mut App, busy: usize) -> gpui::Task<Choice> {
    let answers =
        [PromptButton::ok("Stop Agents and Quit"), PromptButton::new("Leave Running"), PromptButton::cancel("Cancel")];
    let detail = if busy == 1 {
        "An agent is busy. Leave Running quits and keeps it going. Stop Agents and Quit ends the agents this app started."
    } else {
        "Some agents are busy. Leave Running quits and keeps them going. Stop Agents and Quit ends the agents this app started."
    };
    let answer = window.prompt(PromptLevel::Warning, "Quit mu with agents running?", Some(detail), &answers, cx);
    cx.spawn(async move |_| match answer.await {
        Ok(0) => Choice::StopAndQuit,
        Ok(1) => Choice::LeaveRunning,
        _ => Choice::Cancel,
    })
}

/// Stops each agent and forgets it. A failure to stop one is returned, and the rest are still tried: the app is
/// quitting and has nowhere to show it, so the caller prints them.
pub fn stop_all(mu: &Path, started: &Path, ids: &[String]) -> Vec<String> {
    let mut failed = Vec::new();
    for id in ids {
        match launch::stop_agent(mu, id) {
            Ok(()) => {
                if let Err(e) = Started::remove(started, id) {
                    failed.push(format!("{id}: cannot update {}: {e}", started.display()));
                }
            }
            Err(e) => failed.push(format!("{id}: {e}")),
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, running: bool, waiting: bool) -> AgentRow {
        AgentRow {
            id: id.into(),
            cwd: String::new(),
            started: 0,
            title: None,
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
    fn every_started_agent_that_is_listed_is_stopped_and_no_other() {
        let live = [row("a", false, false), row("c", true, false), row("d", false, false)];
        let p = plan(&started(&["a", "b"]), &live);
        assert_eq!(p, Plan { stop: vec!["a".into()], forget: vec!["b".into()], busy: 0 });
    }

    #[test]
    fn busy_counts_a_running_turn_or_a_waiting_request_of_the_started_agents_only() {
        let live = [row("a", true, false), row("b", false, true), row("c", false, false), row("other", true, true)];
        let p = plan(&started(&["a", "b", "c"]), &live);
        assert_eq!((p.stop.len(), p.busy, p.forget.len()), (3, 2, 0));
    }

    #[test]
    fn stopping_forgets_the_agents_that_stopped_and_reports_the_rest() {
        use std::os::unix::fs::PermissionsExt;
        let dir = mu_testutil::tmp();
        let mu = dir.path().join("mu");
        std::fs::write(&mu, "#!/bin/sh\n[ \"$3\" = bad ] && { echo 'no such agent' >&2; exit 1; }\nexit 0\n").unwrap();
        std::fs::set_permissions(&mu, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.path().join("started.json");
        for id in ["good", "bad"] {
            Started::add(&file, id).unwrap();
        }
        let failed = stop_all(&mu, &file, &["good".into(), "bad".into()]);
        assert_eq!(failed, ["bad: no such agent".to_string()]);
        let left = Started::load(&file);
        assert!(!left.contains("good") && left.contains("bad"));
    }
}
