//! `mu doctor`: where mu runs from and what in the config does not work, with the fixes.

use super::dependencies::{exit_code, findings, print_findings};
use anyhow::Result;
use mu_common::paths;
use mu_deps::Engine;
use std::io::Write;

const NO_GATEWAY: &str = "none: models served by keys and sign-ins in mu only";

pub fn run(json: bool) -> Result<i32> {
    let inputs = mu_tui::host::dependencies::inputs(&std::env::current_dir()?);
    let engine = Engine::new();
    let gateway = if engine.gateway_url {
        "MU_GATEWAY_URL (an endpoint you set)".to_string()
    } else {
        engine.selected_gateway(&inputs).unwrap_or_else(|| NO_GATEWAY.into())
    };
    let findings = findings(&engine, &inputs);
    let profile = paths::profile().unwrap_or_else(|| "default".into());
    let out = &mut std::io::stdout();
    if json {
        let report = serde_json::json!({
            "version": env!("MU_VERSION"),
            "mu_home": engine.mu_home,
            "profile": profile,
            "config": engine.config_path,
            "gateway": gateway,
            "findings": findings,
        });
        writeln!(out, "{report}")?;
    } else {
        writeln!(out, "mu {}", env!("MU_VERSION"))?;
        writeln!(out, "MU_HOME: {}", engine.mu_home.display())?;
        writeln!(out, "profile: {profile}")?;
        writeln!(out, "config: {}", engine.config_path.display())?;
        writeln!(out, "gateway: {gateway}")?;
        print_findings(out, &findings)?;
    }
    Ok(exit_code(&findings))
}
