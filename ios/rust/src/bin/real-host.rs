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
    live_test::real_hosts::with_simulator_host(home.path(), |port, pin, agent, client| {
        let status = Command::new("scripts/uitest.sh")
            .args(std::env::args_os().skip(1))
            .env("TEST_RUNNER_MU_REAL_HOST", format!("{port} {pin} {agent}"))
            .env("TEST_RUNNER_MU_SIM_IDENTITY", STANDARD.encode(client.private_key().unwrap()))
            .status()
            .expect("launch uitest.sh");
        if status.success() {
            result = ExitCode::SUCCESS;
        }
    });
    result
}
