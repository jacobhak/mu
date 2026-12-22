//! `mu plan ...`: the command line over the plan store in `mu_agent::plans`. `new`, `refine` and `approve`
//! run through headless mode (`plan_run`); `list`, `show` and `drop` print from the store (`run_cli`).
use mu_agent::plans::{drift, store_for};
use mu_base::events::PlanMeta;
use mu_front::host::plans::{
    PARKED_PLAN, PARKED_PLANS, PARKED_PLANS_WIRE, PLAN_TEXT_LIMIT, ParkedPlanArgs, ParkedPlanDetail, ParkedPlanList,
    ParkedPlanRow,
};
use mu_front::host::{Answer, pending};
use serde_json::Value;
use std::path::Path;

fn browser_row(meta: PlanMeta, cwd: &Path) -> ParkedPlanRow {
    ParkedPlanRow {
        id: meta.id,
        title: mu_base::secrets::redact(&meta.title, cwd).text,
        mode: mu_base::secrets::redact(&meta.mode, cwd).text,
        updated: meta.updated,
    }
}

/// The standalone host browses a plan store without touching any agent or taking control.
pub(crate) fn browser_call(cwd: &Path, call: &str, args: Value, wire: u32) -> Option<Answer> {
    if !matches!(call, PARKED_PLANS | PARKED_PLAN) {
        return None;
    }
    if wire < PARKED_PLANS_WIRE {
        return Some(Answer::Ready(Err(format!("parked plans require wire {PARKED_PLANS_WIRE}"))));
    }
    let cwd = cwd.to_path_buf();
    Some(match call {
        PARKED_PLANS => pending(args, |(): ()| async move {
            let (rows, warnings) = store_for(&cwd).await.list(false);
            let rows = rows.into_iter().map(|meta| browser_row(meta, &cwd)).collect();
            let warnings = warnings.into_iter().map(|warning| mu_base::secrets::redact(&warning, &cwd).text).collect();
            Ok(ParkedPlanList { rows, warnings })
        }),
        PARKED_PLAN => pending(args, |args: ParkedPlanArgs| async move {
            mu_agent::plans::validate_id(&args.id)?;
            let store = store_for(&cwd).await;
            let (meta, content) = store.load_pending(&args.id)?;
            if content.len() > PLAN_TEXT_LIMIT {
                return Err("This plan is too large to read in full on this device".into());
            }
            if !mu_base::secrets::redact(&content, &cwd).hits.is_empty() {
                return Err("This plan contains a secret and cannot be reviewed here".into());
            }
            let drift = drift(&meta, &cwd).await;
            let note =
                format!("Written against {} · {}", mu_agent::plans::base_label(&meta, &cwd).await, drift.describe());
            Ok(ParkedPlanDetail {
                row: browser_row(meta, &cwd),
                content,
                note: mu_base::secrets::redact(&note, &cwd).text,
                stale: matches!(drift, mu_agent::plans::Drift::Changed { .. }),
                git: store.root.is_some(),
            })
        }),
        _ => unreachable!(),
    })
}

#[derive(clap::Subcommand)]
pub enum PlanCmd {
    /// List this repository's plans (pending only unless --all)
    List {
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show a plan, its metadata and drift
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Plan a brief in plan mode without a user and park the result
    New {
        brief: String,
        /// The mode to plan in
        #[arg(long, default_value = "plan")]
        mode: String,
    },
    /// Revise a parked plan headless and park it again
    Refine { id: String, text: Option<String> },
    /// Approve a parked plan and run it headless in this directory
    Approve {
        id: String,
        #[arg(long)]
        anyway: bool,
    },
    /// Drop a parked plan
    Drop { id: String },
}

/// How `mu plan new|refine|approve` runs through `headless::print_mode`.
pub struct PlanRun {
    pub first: mu_base::events::Command,
    pub expect_park: bool,
    /// The mode's headless note is appended to the system prompt.
    pub headless: bool,
}

/// `Err` gives back the store commands (`list`, `show`, `drop`) for `run_cli`.
pub fn plan_run(cmd: PlanCmd) -> Result<PlanRun, PlanCmd> {
    use mu_base::events::{Command, ModeAction};
    match cmd {
        PlanCmd::New { brief, mode } => {
            Ok(PlanRun { first: Command::Mode { name: mode, prompt: Some(brief) }, expect_park: true, headless: true })
        }
        PlanCmd::Refine { id, text } => {
            Ok(PlanRun { first: Command::RefinePlan { id, text }, expect_park: true, headless: true })
        }
        PlanCmd::Approve { id, anyway } => Ok(PlanRun {
            first: Command::StartPlan { id, decision: ModeAction::Keep { model: None }, anyway },
            expect_park: false,
            headless: false,
        }),
        other => Err(other),
    }
}

fn fail(e: String) -> i32 {
    eprintln!("mu plan: {e}");
    1
}

async fn cli(cmd: PlanCmd, cwd: &Path) -> i32 {
    let store = store_for(cwd).await;
    match cmd {
        PlanCmd::List { all, json } => {
            let (list, warnings) = store.list(all);
            for w in warnings {
                eprintln!("warning: {w}");
            }
            if json {
                let arr: Vec<_> = list
                    .iter()
                    .map(|m| {
                        let mut v = serde_json::to_value(m).unwrap_or_default();
                        v["path"] = store.md_path(&m.id).to_string_lossy().into_owned().into();
                        v
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&arr).unwrap_or_default());
            } else {
                for m in &list {
                    let mode = if m.mode == "plan" { String::new() } else { format!(" [{}]", m.mode) };
                    let date = &m.updated[..m.updated.len().min(10)];
                    println!("{}  {}  {}  {}{mode}", m.id, m.status.name(), date, m.title);
                }
            }
            0
        }
        PlanCmd::Show { id, json } => {
            let (meta, text) = match store.load(&id) {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let d = drift(&meta, cwd).await;
            if json {
                let mut v = serde_json::to_value(&meta).unwrap_or_default();
                v["path"] = store.md_path(&id).to_string_lossy().into_owned().into();
                v["content"] = text.into();
                v["drift"] = d.json();
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                let base = if meta.base.is_none() {
                    "none".to_string()
                } else {
                    mu_agent::plans::base_label(&meta, cwd).await
                };
                let n = store.root.as_deref().map_or(meta.read.len(), |r| meta.files_read(r).len());
                println!("id: {}\ntitle: {}\nstatus: {}", meta.id, meta.title, meta.status.name());
                println!("base: {base}\nread: {n} files\ndrift: {}\n", d.describe());
                print!("{text}");
                if !text.ends_with('\n') {
                    println!();
                }
            }
            0
        }
        PlanCmd::Drop { id } => store.drop(&id).map_or_else(fail, |()| 0),
        _ => fail("not a store command".into()),
    }
}

/// `mu plan list|show|drop`; returns the exit code.
pub fn run_cli(cmd: PlanCmd, cwd: &Path) -> i32 {
    let rt = match mu_base::runtime::current_thread_runtime() {
        Ok(r) => r,
        Err(e) => return fail(e.to_string()),
    };
    tokio::task::LocalSet::new().block_on(&rt, cli(cmd, cwd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_browser_lists_only_pending_rows_and_accepts_only_ids() {
        use mu_agent::plans::Save;
        use mu_testutil::{home, repo, rt};

        home();
        let cwd = repo();
        rt().block_on(async {
            let store = store_for(&cwd).await;
            for id in ["inspect", "done"] {
                store
                    .save(Save {
                        slug: id,
                        title: "A plan",
                        content: "# Read it in full\n",
                        read: Vec::new(),
                        session: None,
                        base: None,
                        adopt: None,
                        mode: "plan",
                    })
                    .unwrap();
            }
            store.approve("done", "keep", None).unwrap();
            let call = |name, args| browser_call(&cwd, name, args, PARKED_PLANS_WIRE).unwrap();
            let Answer::Pending(list) = call(PARKED_PLANS, Value::Null) else { panic!("expected a plan list") };
            let list = list.await.unwrap();
            assert_eq!(list["rows"].as_array().unwrap().len(), 1);
            assert_eq!(list["rows"][0]["id"], "inspect");
            assert!(list["rows"][0].get("path").is_none());
            let Answer::Pending(detail) = call(PARKED_PLAN, json!({"id":"inspect"})) else {
                panic!("expected a plan document")
            };
            assert_eq!(detail.await.unwrap()["content"], "# Read it in full\n");
            for id in ["../inspect", "done"] {
                let Answer::Pending(detail) = call(PARKED_PLAN, json!({"id":id})) else {
                    panic!("expected a plan lookup")
                };
                assert!(detail.await.is_err());
            }
            assert!(matches!(call(PARKED_PLAN, json!({"id":"inspect", "path":"/tmp/other"})), Answer::Ready(Err(_))));
            assert!(browser_call(&cwd, "deliver", Value::Null, PARKED_PLANS_WIRE).is_none());
        });
    }

    #[test]
    fn headless_planning_expects_a_park() {
        let new = PlanCmd::New { brief: "b".into(), mode: "plan".into() };
        for cmd in [new, PlanCmd::Refine { id: "x".into(), text: None }] {
            let r = plan_run(cmd).ok().unwrap();
            assert!(r.expect_park && r.headless);
        }
        let r = plan_run(PlanCmd::New { brief: "b".into(), mode: "design".into() }).ok().unwrap();
        assert!(matches!(r.first, mu_base::events::Command::Mode { ref name, .. } if name == "design"));
        let r = plan_run(PlanCmd::Approve { id: "x".into(), anyway: false }).ok().unwrap();
        assert!(!r.expect_park && !r.headless);
        assert!(plan_run(PlanCmd::Drop { id: "x".into() }).is_err());
    }
}
