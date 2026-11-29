//! Quitting: the agents this app started are stopped with it, after asking when one of them is busy. Other
//! agents (attached from the palette, or started by a shell) are left alone: the app did not start them.

use crate::launch::{self, Started};
use gpui::{App, PromptButton, PromptLevel, Window};
use std::path::Path;

/// An agent the app is attached to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub id: String,
    /// A turn is running or a request waits on the user.
    pub busy: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    /// Attached agents the app started: stopped on quit.
    pub stop: Vec<String>,
    /// How many of those are busy.
    pub busy: usize,
}

pub fn plan(started: &Started, attached: &[Attached]) -> Plan {
    let mine: Vec<&Attached> = attached.iter().filter(|a| started.contains(&a.id)).collect();
    Plan { stop: mine.iter().map(|a| a.id.clone()).collect(), busy: mine.iter().filter(|a| a.busy).count() }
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

    fn at(id: &str, busy: bool) -> Attached {
        Attached { id: id.into(), busy }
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
    fn only_attached_agents_the_app_started_are_stopped() {
        let p = plan(&started(&["a", "b"]), &[at("a", false), at("c", true), at("d", false)]);
        assert_eq!(p, Plan { stop: vec!["a".into()], busy: 0 });
    }

    #[test]
    fn a_busy_agent_that_the_app_did_not_start_does_not_ask() {
        let p = plan(&started(&["a"]), &[at("a", false), at("other", true)]);
        assert_eq!(p.busy, 0);
        let p = plan(&started(&["a", "b"]), &[at("a", true), at("b", true)]);
        assert_eq!((p.stop.len(), p.busy), (2, 2));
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
