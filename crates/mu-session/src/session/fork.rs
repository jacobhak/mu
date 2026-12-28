//! Forking a session: a new file holding a copy of the active chain, so the fork carries on from
//! where the original is while the original stays as it was.
use super::file::SessionFile;
use super::format::{TitleSource, chain_lines, load};
use super::list::{id_of, valid_id};
use anyhow::{Context, Result, bail};
use mu_common::{fs::write_private, paths};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Seek, SeekFrom};
use std::path::{Path, PathBuf};

fn paste_names(line: &[u8]) -> impl Iterator<Item = &str> {
    std::str::from_utf8(line).unwrap_or_default().split("local://pastes/").skip(1).filter_map(|rest| {
        let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.' | '/'));
        let name = rest[..end.unwrap_or(rest.len())].trim_end_matches('.');
        let id = name.strip_suffix(".txt")?;
        (id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()).then_some(name)
    })
}

fn copy_pastes(local: &Path, src: &Path, dst: &Path, names: HashSet<String>) -> Result<()> {
    let id = id_of(src);
    if names.is_empty() || !valid_id(&id) {
        return Ok(());
    }
    let root = local.join(id);
    let pastes = root.join("pastes");
    // Missing references don't prevent a fork, and links aren't session-owned paste data.
    for dir in [&root, &pastes] {
        match fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(|| format!("read {}", dir.display())),
        }
    }
    for name in names {
        let from = pastes.join(&name);
        match fs::symlink_metadata(&from) {
            Ok(m) if m.is_file() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("read {}", from.display())),
        }
        let bytes = fs::read(&from).with_context(|| format!("read {}", from.display()))?;
        let to = dst.join("pastes").join(name);
        write_private(&to, &bytes).with_context(|| format!("write {}", to.display()))?;
    }
    Ok(())
}

/// Copies the active chain (without context-limit settings) and its referenced pastes into a new
/// session for `cwd`. Returns the closed, unlocked file's path. Nothing is left behind on failure.
pub fn fork(src: &Path, cwd: &Path) -> Result<PathBuf> {
    let chain = chain_lines(src)?;
    if chain.is_empty() {
        bail!("nothing to fork: the session has no entries yet");
    }
    let title = load(src)?.title;
    let mut out = SessionFile::create_fork(cwd, src)?;
    let path = out.path.clone();
    let local = paths::profile_home().join("local");
    let fork_local = local.join(out.id());
    let copied = (|| -> Result<()> {
        let mut rd = BufReader::new(File::open(src).with_context(|| format!("read {}", src.display()))?);
        let mut line = Vec::new();
        let mut pastes = HashSet::new();
        for e in chain {
            rd.seek(SeekFrom::Start(e.offset))?;
            line.clear();
            rd.read_until(b'\n', &mut line)?;
            if e.context_limit {
                // Keep the chain node so messages and rewinds still refer to the same IDs.
                let mut entry: serde_json::Value = serde_json::from_slice(&line)?;
                entry["customType"] = "fork_omitted".into();
                entry["data"] = serde_json::Value::Null;
                line.clear();
                serde_json::to_writer(&mut line, &entry)?;
            }
            out.copy_entry(&line, &e.id, e.parent.as_deref()).with_context(|| format!("write {}", path.display()))?;
            pastes.extend(paste_names(&line).map(str::to_owned));
        }
        copy_pastes(&local, src, &fork_local, pastes)
    })();
    if let Err(e) = copied {
        drop(out);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(&fork_local);
        return Err(e);
    }
    if let Some(t) = title {
        out.set_title(&t, TitleSource::User);
    }
    out.sync();
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::message::Message;
    use mu_testutil::home;
    use serde_json::json;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn texts(path: &Path) -> Vec<String> {
        load(path)
            .unwrap()
            .messages
            .iter()
            .map(|m| match m {
                Message::User { content, .. } => mu_base::message::text_of(content),
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn a_fork_copies_the_active_chain_and_not_the_abandoned_branch() {
        home();
        let cwd = Path::new("/opt/fork");
        let mut s = SessionFile::create(cwd, None).unwrap();
        s.message(&Message::user("one"));
        let two = s.message(&Message::user("two")).unwrap();
        s.message(&Message::user("three"));
        s.rewind_before(&two).unwrap();
        s.message(&Message::user("two again"));
        s.set_title("Plan", TitleSource::User);
        let src = s.path.clone();

        let forked = fork(&src, cwd).unwrap();
        assert_ne!(forked, src);
        assert_eq!(texts(&forked), ["one", "two again"]);
        assert_eq!(load(&forked).unwrap().title.as_deref(), Some("Plan"));
        let header: serde_json::Value =
            std::fs::read_to_string(&forked).unwrap().lines().nth(1).map(|l| serde_json::from_str(l).unwrap()).unwrap();
        assert_eq!(header["forkedFrom"], json!(src.to_string_lossy()));
        assert!(header.get("parentSession").is_none(), "a fork is not a subagent");

        // The original is untouched, and the fork opens and grows on its own.
        assert_eq!(texts(&src), ["one", "two again"]);
        let mut f = SessionFile::open_append(&forked).unwrap();
        f.message(&Message::user("only in the fork"));
        assert_eq!(texts(&forked), ["one", "two again", "only in the fork"]);
        assert_eq!(texts(&src), ["one", "two again"]);
    }

    #[test]
    fn a_fork_does_not_inherit_context_limits_even_after_rewind() {
        home();
        let cwd = Path::new("/opt/fork-context-limit");
        let mut s = SessionFile::create(cwd, None).unwrap();
        s.message(&Message::user("one"));
        s.context_limit_change("a/x", true);
        s.context_limit_change("b/y", true);
        let two = s.message(&Message::user("two")).unwrap();
        s.context_limit_change("a/x", false);
        s.rewind_after(&two).unwrap();

        let forked = fork(&s.path, cwd).unwrap();
        let links =
            |path: &Path| chain_lines(path).unwrap().into_iter().map(|line| (line.id, line.parent)).collect::<Vec<_>>();
        assert_eq!(links(&forked), links(&s.path));
        assert_eq!(texts(&forked), ["one", "two"]);
        assert!(load(&forked).unwrap().max_context_models.is_empty());

        let mut f = SessionFile::open_append(&forked).unwrap();
        f.rewind_before(&two).unwrap();
        let loaded = load(&forked).unwrap();
        assert!(loaded.max_context_models.is_empty());
        assert!(loaded.warnings.is_empty());
        assert_eq!(texts(&forked), ["one"]);
        assert_eq!(load(&s.path).unwrap().max_context_models, HashSet::from(["a/x".into(), "b/y".into()]));
    }

    #[test]
    fn a_fork_copies_only_pastes_referenced_by_its_active_chain() {
        home();
        let cwd = Path::new("/opt/fork-pastes");
        let mut s = SessionFile::create(cwd, None).unwrap();
        let local = paths::profile_home().join("local");
        let src = local.join(s.id());
        let name = || format!("{}.txt", uuid::Uuid::new_v4());
        let kept = name();
        let abandoned = name();
        let linked = name();
        let unreferenced = name();
        let paste = |name: &str| Message::user(&format!("[Pasted text, 2 lines: local://pastes/{name}]"));
        s.message(&paste(&kept));
        let discarded = s.message(&paste(&abandoned)).unwrap();
        s.rewind_before(&discarded).unwrap();
        s.message(&paste(&linked));
        s.message(&paste(&name())); // A missing file does not prevent a fork.
        s.message(&Message::user(&format!("local://plan.md and local://pastes/{unreferenced}.bak")));

        let body: &[u8] = b"first\nsecond\n";
        let original = src.join("pastes").join(&kept);
        write_private(&original, body).unwrap();
        write_private(&src.join("pastes").join(&abandoned), b"discarded").unwrap();
        write_private(&src.join("pastes").join(unreferenced), b"unreferenced").unwrap();
        let private = src.join("plan.md");
        write_private(&private, b"not a paste").unwrap();
        symlink(private, src.join("pastes").join(linked)).unwrap();

        let forked = fork(&s.path, cwd).unwrap();
        assert_eq!(texts(&forked), texts(&s.path));
        let dst = local.join(id_of(&forked));
        assert_eq!(fs::read(&original).unwrap(), body);
        assert_eq!(fs::read(dst.join("pastes").join(&kept)).unwrap(), body);
        assert_eq!(fs::read_dir(dst.join("pastes")).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
        assert_eq!(dst.join("pastes").metadata().unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(dst.join("pastes").join(&kept).metadata().unwrap().permissions().mode() & 0o777, 0o600);

        fs::remove_file(original).unwrap();
        let forked_again = fork(&forked, cwd).unwrap();
        assert_eq!(fs::read(local.join(id_of(&forked_again)).join("pastes").join(kept)).unwrap(), body);
    }

    #[test]
    fn forking_an_empty_session_is_refused() {
        home();
        let s = SessionFile::create(Path::new("/opt/fork-empty"), None).unwrap();
        let e = fork(&s.path, Path::new("/opt/fork-empty")).unwrap_err().to_string();
        assert!(e.contains("nothing to fork"), "{e}");
    }
}
