//! Where a draft tile can start its agent: this machine or a remote (`[sessions] sources`), and a folder on it. The
//! folders offered are the ones agents lately ran in, read from the agent list's last poll.

use crate::watch::Roster;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How many recent folders a draft's folder pop-up lists.
pub const MAX_FOLDERS: usize = 8;

/// The folder of a remote that has no agent to say where it last worked: the remote shell expands it.
const REMOTE_HOME: &str = "~";

/// The machine a draft's agent will start on.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum DraftHost {
    #[default]
    Local,
    Remote(String),
}

/// How to reach a remote host to list directories for "Other Folder…".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirTarget {
    Host(String),
    Observer { command: String, key: Option<PathBuf> },
}

/// The hosts and folders a draft can pick from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// The remotes' names, sorted.
    remotes: Vec<String>,
    /// Folders of this machine's agents and sessions, newest first, each once.
    local: Vec<PathBuf>,
    /// The same for the rows of each remote.
    remote: HashMap<String, Vec<PathBuf>>,
    /// How to query `complete_dirs` on each remote host.
    dir_targets: HashMap<String, DirTarget>,
}

impl Places {
    /// What the last poll lists: the remotes that can start an agent, and where agents ran.
    pub fn of(roster: &Roster) -> Self {
        let local = roster
            .stored
            .iter()
            .filter(|s| !s.cwd.is_empty())
            .map(|s| (s.modified, PathBuf::from(&s.cwd)))
            .chain(
                roster
                    .local
                    .iter()
                    .filter(|a| !a.cwd.is_empty())
                    .map(|a| (a.started.max(a.modified.unwrap_or(0)), PathBuf::from(&a.cwd))),
            )
            .collect();
        let remote = roster
            .remote
            .iter()
            .filter_map(|r| {
                let cwd = r.live.cwd.clone()?;
                let started = r.live.started.parse::<jiff::Timestamp>().map_or(0, |t| t.as_second());
                Some((r.host_label().to_string(), started.max(r.modified.map_or(0, unix)), cwd))
            })
            .collect();
        let mut dir_targets: HashMap<String, DirTarget> =
            roster.host_commands.iter().map(|(name, cmd)| (name.clone(), DirTarget::Host(cmd.clone()))).collect();
        for row in &roster.remote {
            if let (Some(name), Some(command)) = (&row.host, &row.attach) {
                dir_targets.entry(name.clone()).or_insert_with(|| DirTarget::Observer {
                    command: command.clone(),
                    key: row.state_key.as_ref().map(PathBuf::from),
                });
            }
        }
        let mut places = Self::stamped(roster.targets.keys().cloned().collect(), local, remote);
        places.dir_targets = dir_targets;
        places
    }

    /// The places from folders with the unix second an agent last ran in them.
    pub fn stamped(mut remotes: Vec<String>, local: Vec<(i64, PathBuf)>, remote: Vec<(String, i64, PathBuf)>) -> Self {
        remotes.sort();
        remotes.dedup();
        let mut by_host: HashMap<String, Vec<(i64, PathBuf)>> = HashMap::new();
        for (host, at, dir) in remote {
            by_host.entry(host).or_default().push((at, dir));
        }
        Self {
            remotes,
            local: newest_first(local),
            remote: by_host.into_iter().map(|(host, dirs)| (host, newest_first(dirs))).collect(),
            dir_targets: HashMap::new(),
        }
    }

    /// How to reach `host` for directory completion, if known.
    pub fn dir_target(&self, host: &str) -> Option<&DirTarget> {
        self.dir_targets.get(host)
    }

    /// This machine, then the remotes by name.
    pub fn hosts(&self) -> Vec<DraftHost> {
        std::iter::once(DraftHost::Local).chain(self.remotes.iter().cloned().map(DraftHost::Remote)).collect()
    }

    /// The folder an agent last ran in on `host`.
    pub fn latest(&self, host: &DraftHost) -> Option<&Path> {
        self.recent(host).first().map(PathBuf::as_path)
    }

    /// The folder a draft moved to `host` starts in: where `start` says for this machine, else the remote's latest
    /// folder, or its home.
    pub fn dir_on(&self, host: &DraftHost, start: &Path) -> PathBuf {
        match host {
            DraftHost::Local => start.to_path_buf(),
            DraftHost::Remote(_) => self.latest(host).map_or_else(|| PathBuf::from(REMOTE_HOME), Path::to_path_buf),
        }
    }

    /// The folder pop-up's rows: the recent folders of `host`, newest first, at most `MAX_FOLDERS`; `current` is one
    /// of them, put first when no recent folder is it.
    pub fn folders(&self, host: &DraftHost, current: &Path) -> Vec<PathBuf> {
        let mut shown: Vec<PathBuf> = self.recent(host).iter().take(MAX_FOLDERS).cloned().collect();
        if !shown.iter().any(|d| d == current) {
            shown.truncate(MAX_FOLDERS - 1);
            shown.insert(0, current.to_path_buf());
        }
        shown
    }

    fn recent(&self, host: &DraftHost) -> &[PathBuf] {
        match host {
            DraftHost::Local => &self.local,
            DraftHost::Remote(name) => self.remote.get(name).map_or(&[][..], Vec::as_slice),
        }
    }
}

/// A folder's name for a button or a row: its last component, `~` for the home folder (`home`, on this machine).
pub fn folder_name(dir: &Path, home: Option<&Path>) -> String {
    if home == Some(dir) {
        return "~".into();
    }
    dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The names of `dirs` as a list shows them: the last component, or the path under `~` where two share one.
pub fn folder_names(dirs: &[PathBuf], home: Option<&Path>) -> Vec<String> {
    let names: Vec<String> = dirs.iter().map(|d| folder_name(d, home)).collect();
    dirs.iter()
        .zip(&names)
        .map(|(dir, name)| {
            if names.iter().filter(|n| *n == name).count() < 2 {
                return name.clone();
            }
            // gate: allow(swallowed-error) a folder outside home is shown by its full path (the None arm)
            match home.and_then(|h| dir.strip_prefix(h).ok()) {
                Some(rest) => Path::new("~").join(rest).display().to_string(),
                None => dir.display().to_string(),
            }
        })
        .collect()
}

fn newest_first(mut dirs: Vec<(i64, PathBuf)>) -> Vec<PathBuf> {
    dirs.sort_by_key(|(at, _)| Reverse(*at));
    let mut out: Vec<PathBuf> = Vec::new();
    for (_, dir) in dirs {
        if !dir.as_os_str().is_empty() && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

fn unix(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn places() -> Places {
        Places::stamped(
            vec!["gpu-box".into(), "dev-vm".into(), "dev-vm".into()],
            vec![(10, p("/w/old")), (30, p("/w/new")), (20, p("/w/mid")), (5, p("/w/new"))],
            vec![
                ("dev-vm".into(), 100, p("/srv/a")),
                ("dev-vm".into(), 300, p("/srv/b")),
                ("gpu-box".into(), 1, p("/data")),
            ],
        )
    }

    #[test]
    fn this_machine_comes_first_and_the_remotes_by_name() {
        assert_eq!(
            places().hosts(),
            [DraftHost::Local, DraftHost::Remote("dev-vm".into()), DraftHost::Remote("gpu-box".into())]
        );
        assert_eq!(Places::default().hosts(), [DraftHost::Local]);
    }

    #[test]
    fn folders_are_newest_first_and_each_once() {
        let got = places().folders(&DraftHost::Local, Path::new("/w/mid"));
        assert_eq!(got, [p("/w/new"), p("/w/mid"), p("/w/old")]);
        let remote = places().folders(&DraftHost::Remote("dev-vm".into()), Path::new("/srv/a"));
        assert_eq!(remote, [p("/srv/b"), p("/srv/a")]);
    }

    #[test]
    fn at_most_eight_folders_and_the_current_one_is_always_among_them() {
        let many = Places::stamped(Vec::new(), (0..20).map(|i| (i, p(&format!("/d/{i}")))).collect(), Vec::new());
        let got = many.folders(&DraftHost::Local, Path::new("/d/19"));
        assert_eq!(got.len(), MAX_FOLDERS);
        assert_eq!((got[0].clone(), got[7].clone()), (p("/d/19"), p("/d/12")));
        let got = many.folders(&DraftHost::Local, Path::new("/elsewhere"));
        assert_eq!(got.len(), MAX_FOLDERS);
        assert_eq!((got[0].clone(), got[1].clone(), got[7].clone()), (p("/elsewhere"), p("/d/19"), p("/d/13")));
        let got = many.folders(&DraftHost::Local, Path::new("/d/0"));
        assert_eq!((got.len(), got[0].clone()), (MAX_FOLDERS, p("/d/0")), "an old current folder still shows");
    }

    #[test]
    fn a_host_with_no_rows_lists_only_the_current_folder() {
        let got = places().folders(&DraftHost::Remote("nowhere".into()), Path::new("~"));
        assert_eq!(got, [p("~")]);
    }

    #[test]
    fn a_remote_starts_in_its_latest_folder_or_home() {
        let start = p("/start");
        let places = places();
        assert_eq!(places.dir_on(&DraftHost::Remote("dev-vm".into()), &start), p("/srv/b"));
        assert_eq!(places.dir_on(&DraftHost::Remote("nowhere".into()), &start), p("~"));
        assert_eq!(places.dir_on(&DraftHost::Local, &start), start);
    }

    #[test]
    fn names_are_the_last_component_and_the_path_where_two_collide() {
        let home = p("/Users/me");
        let dirs = [p("/Users/me"), p("/Users/me/a/mu"), p("/Users/me/b/mu"), p("/srv/x")];
        assert_eq!(folder_names(&dirs, Some(&home)), ["~", "~/a/mu", "~/b/mu", "x"]);
        assert_eq!(folder_names(&[p("~"), p("/")], None), ["~", "/"]);
    }
}
