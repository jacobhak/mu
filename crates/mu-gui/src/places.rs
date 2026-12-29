//! Where a draft can start, and the profile's recent folders on each host.

use crate::watch::Roster;
use mu_common::paths::Home;
use mu_front::limits::MAX_RECENT_PROJECTS;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A remote with no recent folders starts in its own home.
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

/// Each host's last distinct folders with the time they were used, in Unix microseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct RecentProjects {
    local: Vec<(i64, PathBuf)>,
    remote: BTreeMap<String, Vec<(i64, PathBuf)>>,
}

impl RecentProjects {
    pub fn picked(host: DraftHost, dir: PathBuf) -> Self {
        let mut projects = Self::default();
        let dirs = match host {
            DraftHost::Local => &mut projects.local,
            DraftHost::Remote(name) => projects.remote.entry(name).or_default(),
        };
        dirs.push((unix(SystemTime::now()), dir));
        projects
    }

    pub fn observed(roster: &Roster) -> Self {
        let local = roster
            .stored
            .iter()
            .map(|s| (micros(s.modified), PathBuf::from(&s.cwd)))
            .chain(roster.local.iter().map(|a| (micros(a.started.max(a.modified.unwrap_or(0))), PathBuf::from(&a.cwd))))
            .collect();
        let mut remote: BTreeMap<String, Vec<_>> = BTreeMap::new();
        for ((host, _), row) in &roster.remote_stored {
            remote.entry(host.clone()).or_default().push((micros(row.modified), PathBuf::from(&row.cwd)));
        }
        for row in &roster.remote {
            if let Some(dir) = &row.live.cwd {
                let started = row.live.started.parse::<jiff::Timestamp>().map_or(0, |t| micros(t.as_second()));
                let modified =
                    roster.remote_stored.get(&crate::watch::remote_key(row)).map_or(0, |s| micros(s.modified));
                remote
                    .entry(row.host_label().to_string())
                    .or_default()
                    .push((started.max(modified).max(row.modified.map_or(0, unix)), dir.clone()));
            }
        }
        Self { local, remote }
    }

    pub fn merge(&mut self, incoming: &Self) -> bool {
        let mut changed = merge_dirs(&mut self.local, &incoming.local);
        for (host, dirs) in &incoming.remote {
            changed |= merge_dirs(self.remote.entry(host.clone()).or_default(), dirs);
        }
        changed
    }

    pub fn load(home: &Home) -> io::Result<Self> {
        crate::guard::blocking("reading recent projects");
        let path = recent_file(home);
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, home: &Home) -> io::Result<()> {
        crate::guard::blocking("saving recent projects");
        let path = recent_file(home);
        std::fs::create_dir_all(home.profile_home().join("gui"))?;
        let _lock = mu_common::fs::FileLock::exclusive(&path.with_extension("lock"))?;
        let mut saved = Self::load(home)?;
        if saved.merge(self) {
            let text = serde_json::to_string(&saved).map_err(io::Error::other)?;
            mu_common::fs::write_atomic(&path, text.as_bytes())?;
        }
        Ok(())
    }
}

fn recent_file(home: &Home) -> PathBuf {
    home.profile_home().join("gui").join("recent-projects.json")
}

fn merge_dirs(held: &mut Vec<(i64, PathBuf)>, incoming: &[(i64, PathBuf)]) -> bool {
    let mut ranked: Vec<_> = held.iter().chain(incoming).filter(|(_, dir)| !dir.as_os_str().is_empty()).collect();
    ranked.sort_by(|(a, ap), (b, bp)| b.cmp(a).then_with(|| ap.cmp(bp)));
    let mut next = Vec::new();
    for (at, dir) in ranked {
        if !next.iter().any(|(_, seen)| seen == dir) {
            next.push((*at, dir.clone()));
            if next.len() == MAX_RECENT_PROJECTS {
                break;
            }
        }
    }
    let changed = *held != next;
    if changed {
        *held = next;
    }
    changed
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
    pub fn of(roster: &Roster, recent: &RecentProjects) -> Self {
        let mut remotes: Vec<_> = roster.targets.keys().cloned().collect();
        remotes.sort();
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
        Self::from_recent(remotes, recent, dir_targets)
    }

    fn from_recent(remotes: Vec<String>, recent: &RecentProjects, dir_targets: HashMap<String, DirTarget>) -> Self {
        let paths = |dirs: &[(i64, PathBuf)]| dirs.iter().map(|(_, dir)| dir.clone()).collect();
        Self {
            remotes,
            local: paths(&recent.local),
            remote: recent.remote.iter().map(|(host, dirs)| (host.clone(), paths(dirs))).collect(),
            dir_targets,
        }
    }

    #[cfg(any(test, feature = "shots"))]
    pub fn stamped(mut remotes: Vec<String>, local: Vec<(i64, PathBuf)>, remote: Vec<(String, i64, PathBuf)>) -> Self {
        remotes.sort();
        remotes.dedup();
        let mut incoming = RecentProjects { local, remote: BTreeMap::new() };
        for (host, at, dir) in remote {
            incoming.remote.entry(host).or_default().push((at, dir));
        }
        let mut recent = RecentProjects::default();
        recent.merge(&incoming);
        Self::from_recent(remotes, &recent, HashMap::new())
    }

    /// How to reach `host` for directory completion, if known.
    pub fn dir_target(&self, host: &str) -> Option<&DirTarget> {
        self.dir_targets.get(host)
    }

    /// This machine, then the remotes by name.
    pub fn hosts(&self) -> Vec<DraftHost> {
        std::iter::once(DraftHost::Local).chain(self.remotes.iter().cloned().map(DraftHost::Remote)).collect()
    }

    /// The latest folder used or picked on `host`.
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

    /// Recent folders, newest first; put `current` first if it isn't already listed.
    pub fn folders(&self, host: &DraftHost, current: &Path) -> Vec<PathBuf> {
        let mut shown = self.recent(host).to_vec();
        if !shown.iter().any(|d| d == current) {
            shown.truncate(MAX_RECENT_PROJECTS - 1);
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

fn micros(seconds: i64) -> i64 {
    seconds.saturating_mul(1_000_000)
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros().try_into().unwrap_or(i64::MAX))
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
        assert_eq!(got.len(), MAX_RECENT_PROJECTS);
        assert_eq!((got[0].clone(), got[7].clone()), (p("/d/19"), p("/d/12")));
        let got = many.folders(&DraftHost::Local, Path::new("/elsewhere"));
        assert_eq!(got.len(), MAX_RECENT_PROJECTS);
        assert_eq!((got[0].clone(), got[1].clone(), got[7].clone()), (p("/elsewhere"), p("/d/19"), p("/d/13")));
        let got = many.folders(&DraftHost::Local, Path::new("/d/0"));
        assert_eq!((got.len(), got[0].clone()), (MAX_RECENT_PROJECTS, p("/d/0")), "an old current folder still shows");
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
    fn remote_session_activity_moves_its_project_ahead_of_newer_agents() {
        use mu_base::lifecycle::{Group, Observation, Refusal, SessionRow};
        use mu_front::host::sessions::SourceRow;
        let agent = |id, cwd, started| {
            serde_json::from_value::<SourceRow>(serde_json::json!({"id": id, "cwd": cwd, "started": started}))
                .unwrap()
                .row("here")
                .0
        };
        let mut roster = Roster {
            remote: vec![agent("older", "/work/older", 1), agent("newer", "/work/newer", 2)],
            ..Roster::default()
        };
        let host = DraftHost::Remote("here".into());
        let mut recent = RecentProjects::default();
        recent.merge(&RecentProjects::observed(&roster));
        assert_eq!(Places::of(&roster, &recent).latest(&host), Some(Path::new("/work/newer")));

        let row = SessionRow {
            id: "older".into(),
            cwd: "/work/older".into(),
            path: p("/s/older.jsonl"),
            title: "Older".into(),
            modified: 3,
            group: Group::Idle,
            observation: Observation::Unavailable { reason: Refusal::Unavailable },
        };
        roster.remote_stored.insert(("here".into(), "older".into()), row);
        recent.merge(&RecentProjects::observed(&roster));
        assert_eq!(Places::of(&roster, &recent).latest(&host), Some(Path::new("/work/older")));
    }

    #[test]
    fn recent_projects_keep_eight_distinct_folders_per_host_and_profile_on_disk() {
        let root = mu_testutil::tmp();
        let home = Home::at(root.path());
        let other_profile = home.clone().with_profile(Some("other".into()));
        let dirs: Vec<_> = (0..10).map(|i| (i, p(&format!("/work/{i}")))).collect();
        let older = RecentProjects { local: dirs.clone(), remote: BTreeMap::new() };
        let newer = RecentProjects {
            local: vec![(11, p("/work/2")), (12, PathBuf::new())],
            remote: BTreeMap::from([("here".into(), dirs), ("there".into(), vec![(1, p("/work/0"))])]),
        };
        crate::guard::background(|| {
            newer.save(&home).unwrap();
            older.save(&home).unwrap();
            RecentProjects::default().save(&other_profile).unwrap();
            let saved = RecentProjects::load(&home).unwrap();
            let places = Places::of(&Roster::default(), &saved);
            let local = places.folders(&DraftHost::Local, Path::new("/work/2"));
            let remote = places.folders(&DraftHost::Remote("here".into()), Path::new("/work/2"));
            let expected: Vec<_> =
                std::iter::once(p("/work/2")).chain((3..10).rev().map(|i| p(&format!("/work/{i}")))).collect();
            assert_eq!(local, expected);
            assert_eq!(remote, (2..10).rev().map(|i| p(&format!("/work/{i}"))).collect::<Vec<_>>());
            assert_eq!(places.folders(&DraftHost::Remote("there".into()), Path::new("/work/0")), [p("/work/0")]);
            assert_eq!(RecentProjects::load(&other_profile).unwrap(), RecentProjects::default());
        });
    }

    #[test]
    fn names_are_the_last_component_and_the_path_where_two_collide() {
        let home = p("/Users/me");
        let dirs = [p("/Users/me"), p("/Users/me/a/mu"), p("/Users/me/b/mu"), p("/srv/x")];
        assert_eq!(folder_names(&dirs, Some(&home)), ["~", "~/a/mu", "~/b/mu", "x"]);
        assert_eq!(folder_names(&[p("~"), p("/")], None), ["~", "/"]);
    }
}
