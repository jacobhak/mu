use super::local::{Local, Registry};
use super::{Answer, Pushed, encode, pending};
use mu_base::dependencies::{
    DEPENDENCIES, DEPENDENCY_CANCEL, DEPENDENCY_PLAN, DEPENDENCY_RUN, DEPENDENCY_STEP, Plan, PlanRequest, RunRequest,
    Step,
};
use mu_common::paths;
use mu_deps::{Cancel, Engine, Inputs, Prepared};
use mu_tools::mcp::config::{self, Kind};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

type InputsFn = Arc<dyn Fn(&Path) -> Inputs + Send + Sync>;

/// The plan the host will run when asked, and the action that is running.
pub(super) struct Held {
    pub(super) engine: Arc<Engine>,
    pub(super) inputs: InputsFn,
    stored: RefCell<Option<Stored>>,
    running: RefCell<Option<Cancel>>,
}

struct Stored {
    prepared: Prepared,
    req: PlanRequest,
}

impl Default for Held {
    fn default() -> Self {
        Self {
            engine: Arc::new(Engine::new()),
            inputs: Arc::new(inputs),
            stored: RefCell::default(),
            running: RefCell::default(),
        }
    }
}

pub(super) fn register(r: &mut Registry) {
    r.add(DEPENDENCIES, list);
    r.add(DEPENDENCY_PLAN, plan);
    r.add(DEPENDENCY_RUN, run);
    r.add(DEPENDENCY_CANCEL, cancel);
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| format!("the dependency check failed: {e}"))
}

fn engine_inputs(l: &Local) -> (Arc<Engine>, InputsFn, PathBuf) {
    (l.dependencies.engine.clone(), l.dependencies.inputs.clone(), l.cwd())
}

/// `()`: every dependency with its state. Nothing is downloaded.
fn list(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let (engine, inputs, cwd) = engine_inputs(l);
    pending(args, move |(): ()| async move { blocking(move || engine.list(&inputs(&cwd))).await })
}

/// `{id, action}`: what the action would do. The plan is kept, replacing an earlier one, for `run`.
fn plan(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let l = l.clone();
    pending(args, move |req: PlanRequest| async move {
        let (engine, inputs, cwd) = engine_inputs(&l);
        let asked = req.clone();
        let prepared = blocking(move || engine.plan(&inputs(&cwd), &asked)).await??;
        let plan: Plan = prepared.plan.clone();
        *l.dependencies.stored.borrow_mut() = Some(Stored { prepared, req });
        Ok(plan)
    })
}

/// `{plan}`: runs the stored plan once, after planning it again to see that nothing it shows has changed. The
/// steps follow as pushed `DEPENDENCY_STEP`s; the reply only says the run started.
fn run(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let l = l.clone();
    pending(args, move |req: RunRequest| async move {
        let d = &l.dependencies;
        let shown = d
            .stored
            .borrow()
            .as_ref()
            .filter(|s| s.prepared.plan.plan == req.plan)
            .map(|s| (s.req.clone(), s.prepared.plan.clone()));
        let Some((asked, shown)) = shown else {
            return Err("unknown plan: ask for a plan first".to_string());
        };
        if !shown.runnable {
            return Err(format!("{} is not installed by mu: follow the guidance in the plan", shown.id));
        }
        if d.running.borrow().is_some() {
            return Err("an install is already running".to_string());
        }
        let cancel = Cancel::default();
        *d.running.borrow_mut() = Some(cancel.clone());
        let release = |e: String| {
            d.running.borrow_mut().take();
            Err::<(), String>(e)
        };
        let (engine, inputs, cwd) = engine_inputs(&l);
        let fresh = match blocking({
            let (engine, inputs, cwd) = (engine.clone(), inputs.clone(), cwd.clone());
            move || engine.plan(&inputs(&cwd), &asked)
        })
        .await
        {
            Ok(Ok(p)) => p,
            Ok(Err(e)) | Err(e) => return release(e),
        };
        if fresh.plan.facts != shown.facts {
            d.stored.borrow_mut().take();
            return release("the plan changed since it was shown: plan again".to_string());
        }
        let Some(stored) = d.stored.borrow_mut().take_if(|s| s.prepared.plan.plan == req.plan) else {
            return release("unknown plan: ask for a plan first".to_string());
        };
        let Some(op) = stored.prepared.op else {
            return release(format!("{} has nothing for mu to run", shown.id));
        };
        let (push, l) = (l.push.clone(), l.clone());
        tokio::task::spawn_local(async move {
            let (tx, mut rx) = unbounded_channel();
            let mut job = tokio::task::spawn_blocking(move || {
                engine.execute(&op, &cancel, &mut |s| {
                    let _ = tx.send(s);
                })
            });
            let result = loop {
                tokio::select! {
                    Some(s) = rx.recv() => step(&push, s),
                    r = &mut job => break r.unwrap_or_else(|e| Err(format!("the install failed: {e}"))),
                }
            };
            while let Ok(s) = rx.try_recv() {
                step(&push, s);
            }
            if result.is_ok() {
                let plugin = blocking(move || inputs(&cwd).gateway_plugin).await.unwrap_or_default();
                l.plugins.set_gateway_plugin(plugin);
                l.providers.invalidate_gateway_models();
            }
            l.dependencies.running.borrow_mut().take();
            step(&push, Step::Done(result));
        });
        Ok(())
    })
}

/// `()`: stops the running action; nothing running is fine.
fn cancel(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    super::ready(args, |(): ()| {
        if let Some(c) = l.dependencies.running.borrow().as_ref() {
            c.cancel();
        }
        Ok(())
    })
}

fn step(push: &UnboundedSender<Pushed>, s: Step) {
    let _ = push.send(Pushed { name: DEPENDENCY_STEP.into(), data: encode(&s) });
}

/// What the config says about the dependencies, for a session in `cwd`: the profile's config and the commands of
/// the stdio MCP servers that apply there.
pub fn inputs(cwd: &Path) -> Inputs {
    let cfg = mu_base::config::Configs::load();
    let (servers, _) = config::load(cwd, &paths::profile_home());
    let mcp = servers
        .into_iter()
        .filter_map(|s| match s.kind {
            Kind::Stdio { command, .. } => Some((s.name, command)),
            Kind::Http { .. } => None,
        })
        .collect();
    Inputs::from_configs(&cfg, mcp)
}
