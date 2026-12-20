//! `mobile_recent`: the ended sessions of the directories a phone asks for, in one call.

use super::local::Local;
use super::{Answer, pending};
use mu_common::paths;
use mu_session::session::list;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

/// Most distinct directories one call reads.
const MAX_DIRS: usize = 5;
/// Most sessions one answer lists.
const MAX_ENDED: usize = 100;

#[derive(Deserialize)]
struct Args {
    dirs: Vec<String>,
    /// Ids of the live sessions, left out of the answer.
    live: Vec<String>,
}

#[derive(Serialize)]
struct Ended {
    path: String,
    title: String,
    cwd: String,
    modified: i64,
}

#[derive(Serialize)]
struct Recent {
    ended: Vec<Ended>,
    warnings: Vec<String>,
}

pub(super) fn mobile_recent(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |a: Args| {
        let cwd = l.cwd();
        async move {
            tokio::task::spawn_blocking(move || collect(&cwd, &paths::home(), a))
                .await
                .map_err(|e| format!("cannot read the session history: {e}"))
        }
    })
}

fn collect(cwd: &Path, home: &Path, a: Args) -> Recent {
    let live: HashSet<String> = a.live.into_iter().collect();
    let mut seen: Vec<PathBuf> = Vec::new();
    let (mut dirs, mut warnings) = (Vec::new(), Vec::new());
    for dir in a.dirs.iter().filter(|d| !d.trim().is_empty()) {
        let path = paths::expand_tilde(dir, home).unwrap_or_else(|| cwd.join(dir));
        // Session headers hold the canonical directory, as `/cd` records it.
        let resolved = std::fs::canonicalize(&path).and_then(|p| std::fs::read_dir(&p).map(|_| p));
        let key = resolved.as_ref().unwrap_or(&path);
        if seen.contains(key) {
            continue;
        }
        if seen.len() == MAX_DIRS {
            break;
        }
        seen.push(key.clone());
        match resolved {
            Ok(real) => dirs.push(real),
            Err(e) => warnings.push(format!("{dir}: {e}")),
        }
    }
    let ended = list::list_recent_mobile(&dirs, &live, MAX_ENDED)
        .into_iter()
        .map(|s| Ended {
            path: s.path.to_string_lossy().into_owned(),
            title: s.title.filter(|t| !t.trim().is_empty()).unwrap_or(s.first_prompt),
            cwd: s.cwd.unwrap_or_default().to_string_lossy().into_owned(),
            modified: s.modified.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
        })
        .collect();
    Recent { ended, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::local::LocalHost;
    use mu_base::message::Message;
    use mu_session::session::file::SessionFile;
    use serde_json::{Value, json};
    use std::time::Duration;

    fn session(cwd: &Path, prompt: &str, modified: u64) -> PathBuf {
        let mut s = SessionFile::create(cwd, None).unwrap();
        s.message(&Message::user(prompt));
        let file = std::fs::File::options().append(true).open(&s.path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(modified)).unwrap();
        s.path.clone()
    }

    fn args(dirs: &[&str], live: &[String]) -> Args {
        Args { dirs: dirs.iter().map(|d| (*d).to_owned()).collect(), live: live.to_vec() }
    }

    fn prompts(r: &Recent) -> Vec<&str> {
        r.ended.iter().map(|e| e.title.as_str()).collect()
    }

    #[test]
    fn the_call_answers_only_the_asked_directories_from_the_hosts_cwd() {
        mu_testutil::home();
        let root = mu_testutil::tmp();
        let (asked, other) = (root.path().join("asked"), root.path().join("other"));
        std::fs::create_dir_all(&asked).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let ended = session(&asked, "\n  first line  \nsecond", 20);
        let live = session(&asked, "live", 30);
        session(&other, "not asked for", 40);
        mu_testutil::block_on_local(async {
            let (ntx, _nrx) = tokio::sync::mpsc::unbounded_channel();
            let plugins = mu_tools::plugin::host::PluginHost::new(vec![], vec![], ntx, Default::default());
            let gateway = mu_provider::provider::endpoint::GatewaySource::new(plugins.gateway_start())
                .with_plugin(plugins.gateway_peek(), plugins.gateway_prices());
            let providers = Rc::new(mu_provider::provider::client::Providers::for_tests_with_auth(
                Default::default(),
                gateway,
                root.path().join("auth.json"),
            ));
            let host = LocalHost::new(providers, Default::default(), plugins, root.path().to_path_buf());
            let call = |args: Value| async {
                match mobile_recent(&host.local(), args) {
                    Answer::Ready(r) => r,
                    Answer::Pending(f) => f.await,
                }
            };
            let got = call(json!({"dirs": ["asked"], "live": [list::id_of(&live)]})).await.unwrap();
            assert_eq!(
                got,
                json!({
                    "ended": [{"path": ended, "title": "first line", "cwd": asked, "modified": 20}],
                    "warnings": [],
                })
            );
            assert_eq!(call(json!({"dirs": [], "live": []})).await.unwrap(), json!({"ended": [], "warnings": []}));
            assert!(call(json!({"dirs": ["asked"]})).await.unwrap_err().contains("bad arguments"));
        });
    }

    #[test]
    fn directory_spellings_are_one_read_and_bad_ones_warn() {
        mu_testutil::home();
        let root = mu_testutil::tmp();
        let home = root.path();
        let dir = home.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(home.join("file"), "").unwrap();
        session(&dir, "one", 10);
        let absolute = dir.to_string_lossy();
        let got = collect(home, home, args(&["~/work", "work", &absolute, " ", "file", "missing", "missing"], &[]));
        assert_eq!(prompts(&got), ["one"]);
        assert_eq!(got.warnings.len(), 2, "{:?}", got.warnings);
        assert!(got.warnings[0].starts_with("file: ") && got.warnings[1].starts_with("missing: "));
        assert_eq!(prompts(&collect(&dir, home, args(&["~"], &[]))), Vec::<&str>::new(), "~ is home, not the cwd");
    }

    #[test]
    fn at_most_five_directories_are_read_newest_first_then_by_path() {
        mu_testutil::home();
        let root = mu_testutil::tmp();
        let names = ["a", "b", "c", "d", "e", "f"];
        let mut made = Vec::new();
        for (n, name) in names.iter().enumerate() {
            let dir = root.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            // `d` and `e` tie.
            made.push(session(&dir, name, 10 + n.min(3) as u64));
        }
        let got = collect(root.path(), root.path(), args(&names, &[]));
        let mut tied = [(made[3].clone(), "d"), (made[4].clone(), "e")];
        tied.sort();
        assert_eq!(prompts(&got), [tied[0].1, tied[1].1, "c", "b", "a"]);
    }

    #[test]
    fn the_answer_is_capped_after_live_sessions_are_left_out() {
        mu_testutil::home();
        let root = mu_testutil::tmp();
        let dir = root.path();
        let made: Vec<PathBuf> = (0..MAX_ENDED + 3).map(|n| session(dir, &n.to_string(), n as u64)).collect();
        // The oldest file by name was just resumed, so it must not be discarded by the limit.
        std::fs::File::options()
            .append(true)
            .open(&made[0])
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(999))
            .unwrap();
        let live = [list::id_of(&made[MAX_ENDED + 2]), list::id_of(&made[MAX_ENDED + 1])];
        let got = collect(dir, dir, args(&["."], &live));
        assert_eq!(got.ended.len(), MAX_ENDED);
        assert_eq!((got.ended[0].modified, got.ended[MAX_ENDED - 1].modified), (999, 2));
    }
}
