//! Run XCUITest against the same key-pinned loopback host as the mobile API tests.

#![cfg(not(test))]

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_ios_spike::MobileClient;
use std::process::{Command, ExitCode};

#[path = "../live_test.rs"]
mod live_test;

fn main() -> ExitCode {
    let home = mu_testutil::tmp();
    let mut result = ExitCode::FAILURE;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let exec_mode = args.first().is_some_and(|a| a == "--exec");
    if exec_mode && args.len() < 2 {
        eprintln!("usage: real-host --exec <command> [args...]");
        return ExitCode::from(2);
    }
    // A device and no test names means every test.
    let lifecycle =
        exec_mode || args.len() == 1 || args.iter().any(|a| a.to_string_lossy().contains("LifecycleUITests"));
    live_test::real_hosts::with_simulator_host(home.path(), lifecycle, |port, pin, agent, journey, client| {
        let mut command = if exec_mode {
            let mut cmd = Command::new(&args[1]);
            cmd.args(&args[2..]);
            cmd
        } else {
            let mut cmd = Command::new("scripts/uitest.sh");
            cmd.args(&args);
            cmd
        };
        command
            .env("TEST_RUNNER_MU_REAL_HOST", format!("{port} {pin} {agent}"))
            .env("TEST_RUNNER_MU_SIM_IDENTITY", STANDARD.encode(client.private_key().unwrap()));
        if let Some(journey) = journey {
            command.env("TEST_RUNNER_MU_LIFECYCLE", journey);
        }
        let status = command.status().expect("launch test command");
        if status.success() {
            result = ExitCode::SUCCESS;
        }
    });
    result
}
