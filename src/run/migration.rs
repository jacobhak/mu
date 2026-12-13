//! Standalone host end of a move. Never expose this through an attached agent (including observers).
mod git;
mod session;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use mu_common::{paths::Home, text::sh_quote};
use mu_front::{host::sessions::LiveRow, migration::relocate};
use mu_session::session::{list::valid_id, owner::live_sessions};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command, time::Duration};

const CHUNK: usize = 512 * 1024;
const MAX: usize = 1024 * CHUNK;

pub fn run(from: String, id: String, destination: String, attach: bool, json: bool) -> Result<i32> {
    let rt = mu_base::runtime::current_thread_runtime()?;
    let row = tokio::task::LocalSet::new()
        .block_on(&rt, relocate(Home::from_env(), from, id.clone(), destination.clone()))?;
    if json {
        println!("{}", serde_json::to_string(&row)?);
        return Ok(0);
    }
    let cmd = row.attach.context("missing attach command")?;
    println!("Moved {id} to {destination} in {}. Source archived.", row.live.cwd.unwrap_or_default().display());
    if !attach {
        println!("mu --attach {}", sh_quote(&cmd));
        return Ok(0);
    }
    let mut child = Command::new(std::env::current_exe()?);
    child.arg("--attach").arg(cmd).env_remove("MU_ATTACH_HELPER");
    if let Some(helper) = row.helper {
        child.env("MU_ATTACH_HELPER", helper);
    }
    if let Some(key) = row.state_key {
        child.arg("--state-key").arg(key);
    }
    Ok(child.status()?.code().unwrap_or(1))
}

#[derive(Default)]
pub(super) enum Transfer {
    #[default]
    Empty,
    Sending {
        id: String,
        fingerprint: String,
        bytes: Vec<u8>,
        next: usize,
    },
    Receiving {
        id: String,
        bytes: Vec<u8>,
    },
    Installed {
        id: String,
        fingerprint: String,
        path: PathBuf,
        cwd: PathBuf,
    },
}

fn agent(path: &std::path::Path) -> Result<mu_base::live::LiveSession> {
    live_sessions()
        .into_iter()
        .find(|r| r.path == path && r.kind.as_deref() == Some("agent"))
        .context("destination agent not running")
}

impl Transfer {
    pub(super) fn call(&mut self, args: Value) -> Result<Value> {
        let home = Home::from_env();
        let op = args["op"].as_str().context("missing move operation")?;
        let id = args["id"].as_str().unwrap_or_default().to_owned();
        if matches!(op, "begin" | "export") {
            ensure!(valid_id(&id), "invalid session id");
        }
        match (op, &mut *self) {
            ("begin", Self::Empty) => {
                *self = Self::Receiving { id, bytes: vec![] };
                Ok(json!(env!("MU_VERSION")))
            }
            ("export", Self::Empty) => {
                ensure!(args["version"] == env!("MU_VERSION"), "source and destination mu versions differ");
                // A just-closed UI may still be releasing its session lock.
                let until = std::time::Instant::now() + Duration::from_secs(5);
                while live_sessions().iter().any(|r| mu_base::live::id_of(&r.path) == id)
                    && std::time::Instant::now() < until
                {
                    std::thread::sleep(Duration::from_millis(50));
                }
                let (cwd, mut bytes, fingerprint) = session::export(&home, &id)?;
                let split = bytes.len();
                let workspace = git::export(&cwd)?;
                ensure!(split + workspace.len() <= MAX, "session and Git workspace exceed 512 MiB");
                bytes.extend(workspace);
                let meta = json!({"chunks":bytes.len().div_ceil(CHUNK),"split":split,"digest":session::hash(&bytes)});
                *self = Self::Sending { id, fingerprint, bytes, next: 0 };
                Ok(meta)
            }
            ("read", Self::Sending { bytes, next, .. }) => {
                ensure!(args["index"] == *next && *next * CHUNK < bytes.len(), "unexpected move chunk");
                let chunk = &bytes[*next * CHUNK..];
                *next += 1;
                Ok(Value::String(STANDARD.encode(&chunk[..CHUNK.min(chunk.len())])))
            }
            ("write", Self::Receiving { bytes, .. }) => {
                ensure!(
                    args["index"] == bytes.len() / CHUNK && bytes.len().is_multiple_of(CHUNK),
                    "unexpected move chunk"
                );
                let data = STANDARD.decode(args["data"].as_str().context("missing chunk")?)?;
                ensure!(
                    !data.is_empty() && data.len() <= CHUNK && bytes.len() + data.len() <= MAX,
                    "invalid move size"
                );
                bytes.extend(data);
                Ok(Value::Null)
            }
            ("install", Self::Receiving { id, bytes }) => {
                let meta = &args["meta"];
                let split = meta["split"].as_u64().context("missing session length")? as usize;
                ensure!(split < bytes.len() && meta["digest"] == session::hash(bytes), "incomplete move");
                let parent = home.profile_home().join("workspaces");
                fs::create_dir_all(&parent)?;
                let root = parent.join(format!("{id}-{}", uuid::Uuid::new_v4()));
                let cwd = git::import(&bytes[split..], &root)?;
                let path = session::import(&home, id, &cwd, &bytes[..split]).inspect_err(|_| {
                    let _ = fs::remove_dir_all(&root);
                })?;
                let result = json!(cwd);
                let (_, _, fingerprint) = session::export(&home, id)?;
                *self = Self::Installed { id: id.clone(), path, cwd, fingerprint };
                Ok(result)
            }
            ("rollback", Self::Installed { id, fingerprint, .. }) => {
                // A failed launch can still have started an agent. Never retire an owned or changed session.
                let archived = session::archive(&home, id, fingerprint)?;
                *self = Self::Empty;
                Ok(json!(archived))
            }
            ("start", Self::Installed { id, path, cwd, .. }) => {
                let exe = std::env::current_exe()?;
                let out =
                    home.command(&exe).current_dir(cwd).args(["agent", "--detach", "--resume"]).arg(&*path).output()?;
                ensure!(out.status.success(), "starting destination agent: {}", String::from_utf8_lossy(&out.stderr));
                let cmd = format!("{} attach --stdio {id}", sh_quote(&exe.to_string_lossy()));
                Ok(serde_json::to_value(LiveRow {
                    live: agent(path)?,
                    parent: None,
                    modified: None,
                    title: None,
                    host: None,
                    hint: None,
                    attach: Some(cmd),
                    helper: None,
                    state_key: None,
                    actions: vec![],
                })?)
            }
            ("verify", Self::Installed { path, cwd, .. }) => {
                let running = agent(path)?.cwd.context("destination agent has no working directory")?;
                ensure!(
                    running.canonicalize()? == cwd.canonicalize()?,
                    "destination agent is not in the installed workspace"
                );
                Ok(Value::Null)
            }
            ("archive", Self::Sending { id, fingerprint, bytes, next }) if *next == bytes.len().div_ceil(CHUNK) => {
                let path = session::archive(&home, id, fingerprint)?;
                *self = Self::Empty;
                Ok(json!(path))
            }
            _ => bail!("unexpected move operation: {op}"),
        }
    }
}
