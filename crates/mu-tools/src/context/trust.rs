//! Directories the user has marked safe to `@`-import from. An import of a context file that lies
//! outside the project and mu's own directories is refused (`at_imports`); everything under a trusted
//! directory, after symlinks are resolved, is allowed. The store is `<profile home>/context/trusted.json`,
//! an array of canonical directory paths. A grant belongs to the directory, not to the file that imports
//! from it. `/`, the home directory and any directory that contains it (so `~/.ssh`) cannot be trusted.

use std::path::{Path, PathBuf};

fn store() -> PathBuf {
    mu_common::paths::profile_home().join("context/trusted.json")
}

/// A missing or unreadable store trusts nothing.
fn read_store() -> Vec<String> {
    read_at(&store())
}

fn read_at(path: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    serde_json::from_str(&text).unwrap_or_default()
}

/// Whether `dir` (canonical) is too broad to trust: home itself, or a directory that holds it.
fn too_broad(dir: &Path, home: &Path) -> bool {
    let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    home.starts_with(dir)
}

/// The canonical directory `dir` names, or why it cannot be trusted.
pub fn check(dir: &Path, home: &Path) -> Result<PathBuf, String> {
    let canon = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !canon.is_dir() {
        return Err(format!("{}: not a directory", canon.display()));
    }
    if too_broad(&canon, home) {
        return Err(format!(
            "{}: too broad to trust (it is, or contains, your home directory); trust a narrower directory",
            canon.display()
        ));
    }
    Ok(canon)
}

/// The stored directories as written, for listing.
pub fn list() -> Vec<PathBuf> {
    read_store().into_iter().map(PathBuf::from).collect()
}

/// The trusted directories an import may read from: those that exist, canonicalised, and are not too broad.
pub fn roots(home: &Path) -> Vec<PathBuf> {
    read_store()
        .into_iter()
        .filter_map(|d| std::fs::canonicalize(d).ok())
        .filter(|d| d.is_dir() && !too_broad(d, home))
        .collect()
}

/// Trusts `dir`; returns the canonical directory stored.
pub fn trust(dir: &Path, home: &Path) -> Result<PathBuf, String> {
    let canon = check(dir, home)?;
    let s = canon.to_string_lossy().into_owned();
    update(&store(), |m| {
        if !m.contains(&s) {
            m.push(s.clone());
        }
    })
    .map_err(|e| format!("cannot save the trusted directories: {e}"))?;
    Ok(canon)
}

/// Stops trusting `dir`, given as stored or as it resolves now. True when an entry was removed and saved.
pub fn untrust(dir: &Path) -> Result<bool, String> {
    untrust_in(&store(), dir)
}

fn untrust_in(store: &Path, dir: &Path) -> Result<bool, String> {
    let canon = std::fs::canonicalize(dir).ok();
    let mut removed = false;
    update(store, |m| {
        let before = m.len();
        m.retain(|d| {
            let p = Path::new(d);
            p != dir && canon.as_deref() != Some(p)
        });
        removed = m.len() != before;
    })
    .map_err(|e| format!("cannot save the trusted directories: {e}"))?;
    Ok(removed)
}

/// Read-modify-write of the store under its lock.
fn update(path: &Path, edit: impl FnOnce(&mut Vec<String>)) -> std::io::Result<()> {
    let mut lock = path.to_path_buf().into_os_string();
    lock.push(".lock");
    let _guard = mu_common::fs::FileLock::exclusive(Path::new(&lock))?;
    let mut m = read_at(path);
    edit(&mut m);
    let mut text = serde_json::to_string_pretty(&m).map_err(std::io::Error::other)?;
    text.push('\n');
    mu_common::fs::write_atomic(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_testutil::tmp;

    #[test]
    fn round_trip() {
        mu_testutil::home();
        let d = tmp();
        let (home, a, b) = (d.join("home"), d.join("a"), d.join("b"));
        for p in [&home, &a, &b] {
            std::fs::create_dir_all(p).unwrap();
        }
        assert_eq!(trust(&a, &home).unwrap(), std::fs::canonicalize(&a).unwrap());
        trust(&a, &home).unwrap();
        trust(&b, &home).unwrap();
        let canon_a = std::fs::canonicalize(&a).unwrap();
        assert_eq!(list().into_iter().filter(|p| *p == canon_a).count(), 1, "trusting twice stores once");
        let r = roots(&home);
        assert!(r.contains(&std::fs::canonicalize(&a).unwrap()) && r.contains(&std::fs::canonicalize(&b).unwrap()));
        assert_eq!(untrust(&a), Ok(true));
        assert_eq!(untrust(&a), Ok(false), "already gone");
        assert!(!roots(&home).contains(&std::fs::canonicalize(&a).unwrap()));
        assert!(roots(&home).contains(&std::fs::canonicalize(&b).unwrap()), "the other stays");
        untrust(&b).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn root_and_home_and_its_parents_are_refused() {
        let d = tmp();
        let home = d.join("users/me");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        for dir in [Path::new("/"), home.as_path(), home.parent().unwrap(), &d] {
            let e = check(dir, &home).unwrap_err();
            assert!(e.contains("too broad"), "{}: {e}", dir.display());
        }
        assert!(check(&home.join("notes"), &home).is_err(), "missing");
        std::fs::create_dir_all(home.join("notes")).unwrap();
        assert!(check(&home.join("notes"), &home).is_ok(), "a directory under home is fine");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_store_that_cannot_be_written_is_an_error_not_a_removal() {
        let d = tmp();
        let (blocker, a) = (d.join("blocker"), d.join("a"));
        std::fs::write(&blocker, "a file, not a directory").unwrap();
        std::fs::create_dir_all(&a).unwrap();
        let store = blocker.join("trusted.json");
        assert!(untrust_in(&store, &a).is_err(), "a failed save is not reported as a removal");
        let ok = d.join("ok/trusted.json");
        std::fs::create_dir_all(ok.parent().unwrap()).unwrap();
        assert_eq!(untrust_in(&ok, &a), Ok(false), "nothing listed");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn missing_directories_do_not_count() {
        mu_testutil::home();
        let d = tmp();
        let (home, a) = (d.join("home"), d.join("a"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&a).unwrap();
        let canon = trust(&a, &home).unwrap();
        std::fs::remove_dir_all(&a).unwrap();
        assert!(!roots(&home).contains(&canon));
        assert_eq!(untrust(&canon), Ok(true), "still listed, so it can be removed");
        let _ = std::fs::remove_dir_all(d);
    }
}
