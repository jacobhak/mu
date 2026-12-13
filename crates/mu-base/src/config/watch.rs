//! Watches `config.toml` (base + profile overlay) and `models.toml` for changes on disk.
//!
//! Watches parent directories non-recursively, following missing directories as they appear.
//! Directory watches catch atomic saves; debounced file stamps keep unrelated writes from
//! waking callers.

use mu_common::paths::Home;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const DEBOUNCE: Duration = Duration::from_millis(50);

type FileStamp = [i64; 7];

#[cfg(unix)]
fn file_stamp(path: &Path) -> Option<FileStamp> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some([m.dev() as i64, m.ino() as i64, m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec(), m.len() as i64])
}

#[cfg(not(unix))]
fn file_stamp(path: &Path) -> Option<FileStamp> {
    let m = std::fs::metadata(path).ok()?;
    let secs = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs() as i64, d.subsec_nanos() as i64))
        .unwrap_or((0, 0));
    Some([0, 0, secs.0, secs.1, 0, 0, m.len() as i64])
}

fn stamp_all(targets: &[PathBuf]) -> Vec<Option<FileStamp>> {
    targets.iter().map(|p| file_stamp(p)).collect()
}

/// Files whose changes invalidate a profile's `Configs`.
pub fn watched_files(home: &Home) -> Vec<PathBuf> {
    let mut files = home.config_files();
    files.push(home.profile_home().join("models.toml"));
    files
}

fn is_relevant_event(ev: &Event, names: &HashSet<OsString>) -> bool {
    ev.need_rescan() || ev.paths.is_empty() || ev.paths.iter().any(|p| p.file_name().is_some_and(|n| names.contains(n)))
}

fn watch_directory(watcher: &mut RecommendedWatcher, watched: &mut HashSet<PathBuf>, dir: &Path) -> notify::Result<()> {
    if watched.contains(dir) {
        return Ok(());
    }
    let missing = |err: &std::io::Error| err.kind() == ErrorKind::NotFound;
    let metadata = match dir.metadata() {
        Err(err) if missing(&err) => {
            let parent = dir.parent().ok_or_else(|| notify::Error::path_not_found().add_path(dir.into()))?;
            watch_directory(watcher, watched, parent)?;
            // Look again once the ancestor is watched, so creation cannot slip between
            // checking for the directory and subscribing to its parent.
            match dir.metadata() {
                Err(err) if missing(&err) => return Ok(()),
                result => result,
            }
        }
        result => result,
    }
    .map_err(|err| notify::Error::io(err).add_path(dir.into()))?;
    if !metadata.is_dir() {
        return Err(notify::Error::generic("config watch path is not a directory").add_path(dir.into()));
    }
    watcher.watch(dir, RecursiveMode::NonRecursive).map_err(|err| err.add_path(dir.into()))?;
    watched.insert(dir.into());
    Ok(())
}

fn watch_parents(
    watcher: &mut RecommendedWatcher,
    watched: &mut HashSet<PathBuf>,
    targets: &[PathBuf],
) -> notify::Result<()> {
    for dir in targets.iter().filter_map(|target| target.parent()) {
        watch_directory(watcher, watched, dir)?;
    }
    Ok(())
}

/// Keeps the OS file watcher alive; dropping it stops watching and terminates the debounce thread.
pub struct WatchGuard {
    _watcher: Arc<Mutex<RecommendedWatcher>>,
}

/// Signals whenever `config.toml` or `models.toml` for a `Home` changes on disk.
pub struct ConfigWatcher {
    _guard: WatchGuard,
    rx: UnboundedReceiver<()>,
}

impl ConfigWatcher {
    /// Starts watching the config files for `home`. Returns an error if watch setup fails.
    pub fn start(home: &Home) -> notify::Result<Self> {
        let (_guard, rx) = Self::start_parts(home)?;
        Ok(Self { _guard, rx })
    }

    /// Like `start`, but splits the lifetime guard from the receiver for callers that move the
    /// receiver into an async task while holding the guard on a struct.
    pub fn start_parts(home: &Home) -> notify::Result<(WatchGuard, UnboundedReceiver<()>)> {
        let targets = watched_files(home).into_iter().map(std::path::absolute).collect::<std::io::Result<Vec<_>>>()?;
        let initial_stamp = stamp_all(&targets);
        // Match basenames because a backend may use a different spelling of the parent path
        // (e.g. resolving a symlink). Only the exact target stamps can trigger a reload.
        let names =
            targets.iter().flat_map(|p| p.ancestors().filter_map(Path::file_name)).map(OsString::from).collect();
        let (raw_tx, raw_rx) = mpsc::sync_channel::<()>(1);
        let (out_tx, out_rx) = unbounded_channel::<()>();

        let event_tx = raw_tx.clone();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| match res {
            Ok(ev) if is_relevant_event(&ev, &names) => {
                let _ = event_tx.try_send(());
            }
            Err(err) => eprintln!("config watcher: {err}"),
            _ => {}
        })?;
        let mut watched_dirs = HashSet::new();
        watch_parents(&mut watcher, &mut watched_dirs, &targets)?;
        let watcher = Arc::new(Mutex::new(watcher));
        let worker_watcher = Arc::downgrade(&watcher);
        // Catch changes between the initial stamp and the first registrations.
        let _ = raw_tx.try_send(());

        std::thread::Builder::new().name("mu-config-watch".into()).spawn(move || {
            let mut last_stamp = initial_stamp;
            while raw_rx.recv().is_ok() {
                while raw_rx.recv_timeout(DEBOUNCE).is_ok() {}
                let Some(watcher) = worker_watcher.upgrade() else { break };
                let result = watch_parents(
                    &mut watcher.lock().expect("config watcher lock poisoned"),
                    &mut watched_dirs,
                    &targets,
                );
                drop(watcher);
                if let Err(err) = result {
                    eprintln!("cannot extend config watch: {err}");
                    break;
                }
                let now = stamp_all(&targets);
                if now != last_stamp {
                    last_stamp = now;
                    if out_tx.send(()).is_err() {
                        break;
                    }
                }
            }
        })?;

        Ok((WatchGuard { _watcher: watcher }, out_rx))
    }

    /// Waits for the next config file change. Returns `None` if the watcher stopped.
    pub async fn changed(&mut self) -> Option<()> {
        self.rx.recv().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn expect_change(watcher: &mut ConfigWatcher) {
        assert_eq!(tokio::time::timeout(Duration::from_secs(3), watcher.changed()).await.unwrap(), Some(()));
    }

    fn atomic_save(path: &Path, contents: &str) {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, contents).unwrap();
        std::fs::rename(tmp, path).unwrap();
    }

    fn temp_home(tag: &str) -> (Home, PathBuf) {
        let root = std::env::temp_dir().join(format!("mu-watch-{tag}-{}", uuid::Uuid::new_v4()));
        let home = Home::at(root);
        let dir = home.mu_home().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        (home, dir)
    }

    #[tokio::test]
    async fn fires_on_config_write_and_atomic_rename_and_ignores_other_files() {
        let (home, dir) = temp_home("basic");
        let mut w = ConfigWatcher::start(&home).unwrap();

        // Unrelated file in the same directory must not trigger a reload.
        std::fs::write(dir.join("unrelated.txt"), "hello").unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(200), w.changed()).await.is_err());

        // Creating config.toml triggers.
        std::fs::write(dir.join("config.toml"), "[ask]\nnudge = false\n").unwrap();
        expect_change(&mut w).await;

        // Atomic rename (temp file -> config.toml) triggers.
        atomic_save(&dir.join("config.toml"), "[ask]\nnudge = true\n");
        expect_change(&mut w).await;

        // Creating models.toml triggers.
        std::fs::write(dir.join("models.toml"), "[sets.main]\ndefault = \"a/b\"\n").unwrap();
        expect_change(&mut w).await;

        drop(w);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn follows_a_base_directory_created_after_start() {
        let root = mu_testutil::tmp();
        let home = Home::at(root.path().join("late-home"));
        let mut watcher = ConfigWatcher::start(&home).unwrap();
        let config = home.config_path();

        std::fs::create_dir_all(home.mu_home()).unwrap();
        atomic_save(&config, "[ask]\nnudge = false\n");
        expect_change(&mut watcher).await;
        atomic_save(&config, "[ask]\nnudge = true\n");
        expect_change(&mut watcher).await;
    }

    #[tokio::test]
    async fn follows_a_profile_directory_moved_into_place_after_start() {
        let root = mu_testutil::tmp();
        let home = Home::at(root.path()).with_profile(Some("work".into()));
        std::fs::create_dir_all(home.mu_home()).unwrap();
        let mut watcher = ConfigWatcher::start(&home).unwrap();
        let base_config = home.mu_home().join("config.toml");
        atomic_save(&base_config, "[ask]\nnudge = true\n");
        expect_change(&mut watcher).await;

        let staged = root.path().join("staged");
        std::fs::create_dir_all(staged.join("work")).unwrap();
        std::fs::write(staged.join("work/config.toml"), "[ask]\nnudge = false\n").unwrap();
        std::fs::rename(staged, home.mu_home().join("profiles")).unwrap();
        expect_change(&mut watcher).await;

        atomic_save(&home.config_path(), "[ask]\nnudge = true\n");
        expect_change(&mut watcher).await;
        atomic_save(&home.profile_home().join("models.toml"), "[sets.main]\ndefault = \"a/b\"\n");
        expect_change(&mut watcher).await;
        atomic_save(&base_config, "[ask]\nnudge = false\n");
        expect_change(&mut watcher).await;
    }

    #[test]
    fn start_reports_an_unwatchable_parent() {
        let root = mu_testutil::tmp();
        let home = Home::at(root.path());
        std::fs::write(home.mu_home(), "not a directory").unwrap();
        let Err(err) = ConfigWatcher::start(&home) else {
            panic!("started with a file in place of the config directory")
        };
        assert!(err.paths.iter().any(|path| path == home.mu_home()), "{err}");
    }
}
