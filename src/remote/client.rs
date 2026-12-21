//! `mu remote open NAME [--resume ID | -c] [--model M]`: picks or starts an agent on the remote, then runs
//! `mu --attach` on it. `mu remote new` starts an agent and prints the session row for it.

use super::config;
use super::host::{AgentInfo, Remote, StartAgent};
use anyhow::{Context, Result, bail};
use mu_common::text::sh_quote as quote;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// Which session a run asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Want {
    New,
    /// The latest agent there, else the latest session for the directory `start` runs in.
    Latest,
    /// An agent whose id starts with this, else a session by that id.
    Resume(String),
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    Connect(String),
    Start(StartAgent),
}

/// The agents there that a client can join, oldest first.
pub fn agents(remote: &Remote) -> Result<Vec<AgentInfo>> {
    let mut found: Vec<AgentInfo> = remote.list(Some(LIST_TIMEOUT))?.into_iter().filter(AgentInfo::is_agent).collect();
    found.sort_by_key(|a| a.started);
    Ok(found)
}

pub fn plan(want: &Want, agents: &[AgentInfo], model: Option<&str>) -> Result<Plan> {
    let start = StartAgent { model: model.map(str::to_string), ..Default::default() };
    Ok(match want {
        Want::New => Plan::Start(start),
        Want::Latest => match agents.last() {
            Some(a) => Plan::Connect(a.id.clone()),
            None => Plan::Start(StartAgent { continue_latest: true, ..start }),
        },
        Want::Resume(id) => {
            let hits: Vec<&AgentInfo> = agents.iter().filter(|a| a.id.starts_with(id.as_str())).collect();
            match hits.as_slice() {
                [] => Plan::Start(StartAgent { resume: Some(id.clone()), ..start }),
                [a] => Plan::Connect(a.id.clone()),
                _ => bail!(
                    "several agents match {id}: {}",
                    hits.iter().map(|a| a.id.as_str()).collect::<Vec<_>>().join(", ")
                ),
            }
        }
    })
}

/// A session id from what `--resume` was given: an id, or a session file named `<timestamp>_<id>.jsonl`.
fn id_of(p: &Path) -> String {
    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    name.rsplit_once('_').map_or(name.clone(), |(_, id)| id.to_string())
}

/// The shell command line `mu --attach` runs to join agent `id` on remote `name`.
pub(crate) fn connect_command(exe: &Path, name: &str, id: &str) -> String {
    format!("{} remote connect {} {}", quote(&exe.to_string_lossy()), quote(name), quote(id))
}

/// The shell command line mu runs (`MU_ATTACH_HELPER`) to forward ports and move files for agent `id`.
pub(crate) fn helper_command(exe: &Path, name: &str, id: &str) -> String {
    format!("{} remote helper {} {}", quote(&exe.to_string_lossy()), quote(name), quote(id))
}

/// The `mu --attach` arguments that join agent `id` on `remote`.
fn attach_args(exe: &Path, remote: &Remote, id: &str) -> Vec<String> {
    vec![
        "--attach".into(),
        connect_command(exe, remote.name(), id),
        "--state-key".into(),
        remote.state_key_path().to_string_lossy().into_owned(),
    ]
}

/// `mu remote new NAME [--model M] [--dir PATH] [--resume ID]`: starts an agent on the remote, in `PATH` there
/// when given, and prints a session-source row for it (what `/remote new` attaches with). With `--resume ID`, joins
/// the live agent that already holds `ID` if one runs, else starts one that resumes it.
pub fn new_agent(name: &str, model: Option<String>, dir: Option<String>, resume: Option<String>) -> Result<i32> {
    let remotes = config::load();
    let remote = config::pick(&remotes, name)?;
    let id = match resume {
        Some(raw) => {
            let found = agents(remote)?;
            match plan(&Want::Resume(id_of(Path::new(&raw))), &found, model.as_deref())? {
                Plan::Connect(id) => id,
                Plan::Start(mut s) => {
                    s.dir = dir;
                    remote.start(&s)?
                }
            }
        }
        None => remote.start(&StartAgent { model, dir, ..Default::default() })?,
    };
    println!("{}", super::rows::started_row(remote, &id)?);
    Ok(0)
}

/// Joins or starts an agent on the remote and hands the terminal to `mu --attach`. A remote that does not
/// answer is refused with ssh's error; nothing falls back to running here.
pub fn open(name: &str, resume: Option<PathBuf>, continue_latest: bool, model: Option<String>) -> Result<i32> {
    let remotes = config::load();
    let remote = config::pick(&remotes, name)?;
    let found = agents(remote)?;
    let want = match (continue_latest, resume) {
        (true, _) => Want::Latest,
        (false, Some(p)) => Want::Resume(id_of(&p)),
        (false, None) => Want::New,
    };
    let id = match plan(&want, &found, model.as_deref())? {
        Plan::Connect(id) => id,
        Plan::Start(s) => remote.start(&s)?,
    };
    let exe = std::env::current_exe().context("cannot find this program's path")?;
    let err = std::process::Command::new(&exe)
        .args(attach_args(&exe, remote, &id))
        .env("MU_ATTACH_HELPER", helper_command(&exe, remote.name(), &id))
        .exec();
    bail!("cannot run {}: {err}", exe.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(id: &str, started: i64) -> AgentInfo {
        AgentInfo { id: id.into(), cwd: "/w".into(), started, ..Default::default() }
    }

    #[test]
    fn a_new_session_starts_an_agent_with_the_model() {
        let p = plan(&Want::New, &[agent("a1", 1)], Some("p/m")).unwrap();
        assert_eq!(p, Plan::Start(StartAgent { model: Some("p/m".into()), ..Default::default() }));
    }

    #[test]
    fn continue_joins_the_latest_agent_or_starts_one_that_continues() {
        let two = [agent("old", 1), agent("new", 9)];
        assert_eq!(plan(&Want::Latest, &two, None).unwrap(), Plan::Connect("new".into()));
        let p = plan(&Want::Latest, &[], None).unwrap();
        assert_eq!(p, Plan::Start(StartAgent { continue_latest: true, ..Default::default() }));
    }

    #[test]
    fn resume_joins_the_agent_that_has_the_session_else_starts_one() {
        let two = [agent("abc1", 1), agent("abd2", 2)];
        assert_eq!(plan(&Want::Resume("abd".into()), &two, None).unwrap(), Plan::Connect("abd2".into()));
        let e = plan(&Want::Resume("ab".into()), &two, None).unwrap_err().to_string();
        assert_eq!(e, "several agents match ab: abc1, abd2");
        let p = plan(&Want::Resume("zzz".into()), &two, None).unwrap();
        assert_eq!(p, Plan::Start(StartAgent { resume: Some("zzz".into()), ..Default::default() }));
    }

    #[test]
    fn a_session_file_name_gives_its_id() {
        assert_eq!(id_of(Path::new("abc1")), "abc1");
        assert_eq!(id_of(Path::new("/s/20260101T000000_abc1.jsonl")), "abc1");
    }

    #[test]
    fn the_attach_and_helper_commands_quote_every_word_for_sh() {
        let exe = Path::new("/o pt/mu");
        assert_eq!(connect_command(exe, "far", "a'b"), r"'/o pt/mu' remote connect 'far' 'a'\''b'");
        assert_eq!(helper_command(exe, "far", "a'b"), r"'/o pt/mu' remote helper 'far' 'a'\''b'");
        let remote =
            Remote::new("far".into(), mu_base::config::MuRemote { host: "h".into(), state_key: Some("/k/id".into()) });
        let a = attach_args(exe, &remote, "x");
        assert_eq!(a[0], "--attach");
        assert_eq!(a[1], "'/o pt/mu' remote connect 'far' 'x'");
        assert_eq!(&a[2..], ["--state-key", "/k/id"]);
    }
}
