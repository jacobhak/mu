//! Directories context files may `@`-import from beyond the project and mu's own (table row "Context"):
//! granting, revoking and listing them. A change reloads the host's context, which is what reports the
//! imports that are still refused.

use super::cwd::load_context;
use super::local::{Local, Registry};
use super::{Answer, pending, ready};
use mu_common::paths;
use mu_tools::context::{Context, trust};
use std::path::PathBuf;
use std::rc::Rc;

pub use mu_front::host::context::{CONTEXT_LIST, CONTEXT_TRUST, CONTEXT_UNTRUST, RefusedImport, Trusted, dirs_of};

pub(super) fn register(r: &mut Registry) {
    r.add(CONTEXT_TRUST, trust_dirs);
    r.add(CONTEXT_UNTRUST, untrust_dir);
    r.add(CONTEXT_LIST, list);
}

/// The refused imports of a loaded context, as the front end sees them.
pub(super) fn refused_of(ctx: &Context) -> Vec<RefusedImport> {
    ctx.refused_imports
        .iter()
        .map(|r| RefusedImport { importer: r.importer.clone(), path: r.path.clone(), dir: r.dir.clone() })
        .collect()
}

/// Loads the context again for the host's directory, so the changed trust list applies; answers what is still refused.
async fn reload(l: &Rc<Local>) -> Result<Vec<RefusedImport>, String> {
    let cwd = l.cwd();
    let seq = l.set_cwd(cwd.clone());
    let skills_user = l.providers.cfg().omp.skills.enable_claude_user;
    let ctx = tokio::task::spawn_blocking(move || load_context(&cwd, skills_user))
        .await
        .map_err(|e| format!("cannot reload the context: {e}"))?;
    let refused = refused_of(&ctx);
    l.set_ctx(seq, ctx);
    Ok(refused)
}

/// Trusts the given directories, or those of the imports refused now; then reloads the context.
fn trust_dirs(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |dirs: Option<Vec<PathBuf>>| {
        let dirs = dirs.unwrap_or_else(|| dirs_of(&refused_of(&l.ctx())));
        let l = l.clone();
        async move {
            if dirs.is_empty() {
                return Err("no @-import is waiting for trust".to_string());
            }
            let home = paths::home();
            let done = dirs.iter().map(|d| trust::trust(d, &home)).collect::<Result<Vec<_>, _>>()?;
            Ok(Trusted { dirs: done, refused: reload(&l).await? })
        }
    })
}

fn untrust_dir(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |dir: PathBuf| {
        let l = l.clone();
        async move {
            let removed = trust::untrust(&dir)?;
            if removed {
                reload(&l).await?;
            }
            Ok(removed)
        }
    })
}

fn list(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| Ok(trust::list()))
}
