//! Directories context files may `@`-import from beyond the project and mu's own (table row "Context"):
//! granting, revoking and listing them. A change reloads the host's context, which is what reports the
//! imports that are still refused.

use super::cwd::load_context;
use super::local::{Local, Registry};
use super::{Answer, pending, ready};
use mu_common::paths;
use mu_tools::context::{Context, trust};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub use mu_front::host::context::{CONTEXT_LIST, CONTEXT_TRUST, CONTEXT_UNTRUST, RefusedImport, Trusted, dirs_of};
use mu_front::host::context::{CONTEXT_STATUS, CONTEXT_WIRE, Change, TrustStatus};

pub(super) fn register(r: &mut Registry) {
    r.add(CONTEXT_TRUST, trust_dirs);
    r.add(CONTEXT_UNTRUST, untrust_dir);
    r.add(CONTEXT_LIST, list);
    r.add(CONTEXT_STATUS, status);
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

fn trust_status(cwd: &Path) -> TrustStatus {
    TrustStatus { trusted: trust::list(), refused: refused_of(&load_context(cwd, false)) }
}

/// The attach server supplies its negotiated role and the agent's cwd, not a client path.
pub fn mobile_change(cwd: PathBuf, args: serde_json::Value, wire: u32, control: bool) -> Answer {
    if !control {
        return Answer::Ready(Err("Only a controlling connection can change context trust".into()));
    }
    if wire < CONTEXT_WIRE {
        return Answer::Ready(Err("Update and restart the host agent to change Context Trust".into()));
    }
    pending(args, |change: Change| async move {
        tokio::task::spawn_blocking(move || {
            let status = match change {
                Change::Grant(_) => trust_status(&cwd),
                Change::Revoke(_) => TrustStatus { trusted: trust::list(), ..TrustStatus::default() },
            };
            let dir = change.reviewed_dir(&status)?;
            match change {
                Change::Grant(_) => {
                    trust::trust(dir, &paths::home())?;
                }
                Change::Revoke(_) => {
                    if !trust::untrust(dir)? {
                        return Err("That directory is no longer trusted.".into());
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|e| format!("cannot change context trust: {e}"))?
    })
}

fn status(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| Ok(TrustStatus { trusted: trust::list(), refused: refused_of(&l.ctx()) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_write_permission_is_checked_before_parsing_or_reading_paths() {
        let request = |wire, control| mobile_change(PathBuf::new(), serde_json::Value::Null, wire, control);
        assert!(matches!(request(CONTEXT_WIRE, false), Answer::Ready(Err(e)) if e.contains("controlling")));
        assert!(matches!(request(CONTEXT_WIRE - 1, true), Answer::Ready(Err(e)) if e.contains("Update")));
        assert!(matches!(request(CONTEXT_WIRE, true), Answer::Ready(Err(e)) if e.contains("bad arguments")));
    }

    #[tokio::test]
    async fn context_change_persists_only_a_currently_refused_directory() {
        mu_testutil::home();
        let root = mu_testutil::tmp();
        let project = root.join("project");
        let shared = root.join("shared");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&shared).unwrap();
        std::fs::write(project.join("AGENTS.md"), "@../shared/style.md\n").unwrap();
        std::fs::write(shared.join("style.md"), "Not part of the trust report.\n").unwrap();
        let dir = shared.canonicalize().unwrap();
        let mutate = |cwd, change| async move {
            let args = serde_json::to_value(change).unwrap();
            match mobile_change(cwd, args, CONTEXT_WIRE, true) {
                Answer::Ready(reply) => reply,
                Answer::Pending(reply) => reply.await,
            }
        };
        let unrelated = root.join("unrelated");
        std::fs::create_dir(&unrelated).unwrap();
        assert!(mutate(unrelated, Change::Grant(dir.clone())).await.is_err());
        assert!(!trust::list().contains(&dir));
        assert!(trust_status(&project).refused.iter().any(|r| r.dir == dir));
        assert_eq!(mutate(project.clone(), Change::Grant(dir.clone())).await, Ok(serde_json::Value::Null));
        let granted = trust_status(&project);
        assert!(granted.trusted.contains(&dir));
        assert!(!granted.refused.iter().any(|r| r.dir == dir));
        assert_eq!(mutate(project.clone(), Change::Revoke(dir.clone())).await, Ok(serde_json::Value::Null));
        let revoked = trust_status(&project);
        assert!(!revoked.trusted.contains(&dir));
        assert!(revoked.refused.iter().any(|r| r.dir == dir));
    }
}
