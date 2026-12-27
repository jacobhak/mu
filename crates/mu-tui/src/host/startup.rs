//! Start-up: what the UI shows or asks when it opens, and the handful of settings it reads from the
//! host's config.

use super::local::{Local, Registry};
use super::{Answer, ready};
use mu_base::config::models_path;
use mu_common::paths;
use mu_provider::pi_import;
use mu_tools::mcp::config::{self, Kind, McpServer};
use std::rc::Rc;

pub use mu_front::host::startup::{
    DETACH, ImportOffer, RECONNECT, STARTUP, Startup, UntrustedFile, UntrustedServer, omp,
};

/// A server as its file writes it (an untrusted entry is shown unexpanded): a command with its arguments, or a url.
fn as_written(s: &McpServer) -> String {
    match &s.kind {
        Kind::Stdio { command, args, .. } => format!("{command} {}", args.join(" ")).trim_end().to_string(),
        Kind::Http { url, .. } => url.clone(),
    }
}

pub(super) fn register(r: &mut Registry) {
    r.add(STARTUP, startup);
    r.add(DETACH, |_, _| Answer::Ready(Err("not attached: /detach applies to a client of `mu agent`".into())));
    r.add(RECONNECT, |_, _| Answer::Ready(Err("not attached: /reconnect applies to a client of `mu agent`".into())));
}

fn startup(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let store = l.providers.store();
        let mut warnings: Vec<String> = l.plugins.warnings.clone();
        warnings.extend(store.permission_warning());
        warnings.extend(store.check().err().map(|e| e.to_string()));
        let import_offer = l.providers.cfg().import_offer.borrow().as_ref().map(|o| ImportOffer {
            source: omp(),
            preview: None,
            lines: o.lines.clone(),
            models_path: models_path(),
        });
        let pi_import_offer = l.providers.cfg().pi_import_offer.borrow().as_ref().and_then(|plan| {
            let r = pi_import::resolve(plan, l.providers.custom_registry(), store, false);
            (!r.is_empty()).then(|| ImportOffer {
                source: "pi".into(),
                lines: r.lines,
                models_path: models_path(),
                preview: None,
            })
        });
        let all = config::load_all_with(&l.cwd(), &paths::profile_home(), &|_| None).0;
        let untrusted_mcp = config::untrusted_files(&l.cwd(), &paths::profile_home())
            .into_iter()
            .map(|(file, digest, names)| UntrustedFile {
                servers: names
                    .into_iter()
                    .map(|name| {
                        let written = all
                            .iter()
                            .find(|e| !e.trusted && e.file == file && e.server.name == name)
                            .map(|e| as_written(&e.server))
                            .unwrap_or_default();
                        UntrustedServer { name, written }
                    })
                    .collect(),
                file,
                digest,
            })
            .collect();
        Ok(Startup {
            warnings,
            import_offer,
            pi_import_offer,
            untrusted_mcp,
            refused_imports: super::context::refused_of(&l.ctx()),
            predict: l.providers.cfg().mu.predict.enabled,
        })
    })
}
