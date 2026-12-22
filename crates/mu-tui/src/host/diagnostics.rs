//! How the host is set up, read only: `mu doctor`'s facts and the effective configuration with secrets hidden.
use super::local::{Local, Registry};
use super::{Answer, pending};
use mu_common::paths::Home;
use mu_front::host::diagnostics::{CONFIG_INSPECT, ConfigView, DIAGNOSTICS, Diagnostics, DiagnosticsArgs, inspect};
use mu_front::host::remotes::{ConfigFile, Scope};
use std::path::PathBuf;
use std::rc::Rc;

const NO_GATEWAY: &str = "none: models served by keys and sign-ins in mu only";

pub(super) fn register(r: &mut Registry) {
    r.add(DIAGNOSTICS, diagnostics);
    r.add(CONFIG_INSPECT, |_, args| pending(args, |(): ()| async { blocking(config).await }));
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| format!("the check failed: {e}"))
}

fn scoped(home: &Home) -> Vec<(Scope, PathBuf)> {
    let mut files = home.config_files().into_iter();
    let mut out = Vec::new();
    out.extend(files.next().map(|p| (Scope::Shared, p)));
    out.extend(files.next().map(|p| (Scope::Profile, p)));
    out
}

fn config() -> ConfigView {
    let files = scoped(&Home::from_env());
    let refs: Vec<_> = files.iter().map(|(s, p)| (*s, p.as_path())).collect();
    inspect(&refs)
}

fn diagnostics(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let (engine, inputs, cwd) = (l.dependencies.engine.clone(), l.dependencies.inputs.clone(), l.cwd());
    pending(args, move |a: DiagnosticsArgs| async move {
        let dir = a.cwd.map(PathBuf::from).unwrap_or(cwd);
        let github = super::github::status(Some(dir.as_path())).await;
        let home = Home::from_env();
        let view = config();
        let report = blocking(move || {
            let inputs = inputs(&dir);
            let gateway = if engine.gateway_url {
                "MU_GATEWAY_URL (an endpoint you set)".to_owned()
            } else {
                engine.selected_gateway(&inputs).unwrap_or_else(|| NO_GATEWAY.into())
            };
            (gateway, engine.diagnose(&inputs), engine.mu_home.display().to_string())
        })
        .await?;
        Ok(Diagnostics {
            mu_home: report.2,
            profile: home.profile().map(str::to_owned),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            wire: mu_base::wire::WIRE,
            min_wire: mu_base::wire::MIN_WIRE,
            files: view.files.into_iter().collect::<Vec<ConfigFile>>(),
            gateway: report.0,
            findings: report.1,
            github,
            warnings: view.warnings,
        })
    })
}
