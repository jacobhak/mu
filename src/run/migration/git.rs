use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

use super::MAX;

const SIZE_ERROR: &str = "Git workspace exceeds the transfer size limit";

#[derive(Serialize, Deserialize)]
struct Snapshot {
    object_format: String,
    head: String,
    branch: Option<String>,
    cwd: Vec<u8>,
    pack: String,
    index: Vec<Entry>,
    files: Vec<File>,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: Vec<u8>,
    mode: u32,
    oid: String,
}

#[derive(Serialize, Deserialize)]
struct File {
    path: Vec<u8>,
    kind: Kind,
    // None reuses the index blob: clean files don't repeat their content in the snapshot.
    data: Option<String>,
}

#[derive(Serialize, Deserialize)]
enum Kind {
    Regular { executable: bool },
    Symlink,
}

pub(super) fn export(cwd: &Path) -> Result<Vec<u8>> {
    export_with_limit(cwd, MAX)
}

fn export_with_limit(cwd: &Path, limit: usize) -> Result<Vec<u8>> {
    let cwd = cwd.canonicalize().context("resolve session working directory")?;
    let root = command(&cwd, false, &["rev-parse", "--show-toplevel"], None)
        .context("session working directory must be in a Git checkout")?;
    let root = Path::new(OsStr::from_bytes(line(&root)?)).canonicalize()?;
    let relative = cwd.strip_prefix(&root)?.as_os_str().as_bytes().to_vec();
    if !relative.is_empty() {
        validate_path(&relative)?;
    }
    let repo = command(
        &root,
        false,
        &["rev-parse", "--is-inside-work-tree", "--is-shallow-repository", "--show-object-format"],
        None,
    )?;
    let fields = line(&repo)?.split(|&b| b == b'\n').collect::<Vec<_>>();
    ensure!(fields.first() == Some(&b"true".as_slice()), "not a Git worktree");
    ensure!(fields.get(1) == Some(&b"false".as_slice()), "cannot move a shallow Git repository");
    let object_format = std::str::from_utf8(fields.get(2).context("missing Git object format")?)?.to_owned();
    let oid_len = oid_len(&object_format)?;
    check_state(&root)?;
    let (head, branch) = read_head(&root)?;
    validate_oid(&head, oid_len)?;
    let raw_index = list_index(&root)?;
    let index = parse_index(&raw_index, oid_len)?;
    check_intent_to_add(&root, &head)?;

    let mut objects = BTreeSet::from([head.as_str()]);
    let mut paths = BTreeMap::new();
    for entry in &index {
        objects.insert(entry.oid.as_str());
        ensure!(paths.insert(entry.path.as_slice(), Some(entry.oid.as_str())).is_none(), "duplicate Git index path");
    }
    let untracked = list_untracked(&root)?;
    for path in records(&untracked, 0)? {
        validate_path(path)?;
        ensure!(paths.insert(path, None).is_none(), "Git path is both tracked and untracked");
    }

    let mut snapshot = Snapshot {
        object_format,
        head: head.clone(),
        branch: branch.clone(),
        cwd: relative,
        pack: String::new(),
        index: Vec::new(),
        files: Vec::new(),
    };
    let mut budget = Budget(limit);
    serde_json::to_writer(&mut budget, &snapshot)?;
    for (i, entry) in index.iter().enumerate() {
        budget.charge(usize::from(i != 0))?; // comma between array entries
        serde_json::to_writer(&mut budget, entry)?;
    }

    let mut blobs = Blobs::open(&root, false)?;
    for (path, oid) in paths {
        if let Some(file) = read_file(&root, path, oid, &mut blobs, &mut budget, !snapshot.files.is_empty())? {
            snapshot.files.push(file);
        }
    }
    let objects = objects.into_iter().collect::<Vec<_>>().join("\n") + "\n";
    snapshot.index = index;
    let pack = command_with_limit(
        &root,
        false,
        &["pack-objects", "--stdout", "--revs"],
        Some(objects.as_bytes()),
        budget.raw_bytes(),
    )?;
    check_state(&root)?;
    ensure!(
        read_head(&root)? == (head.clone(), branch.clone())
            && raw_index == list_index(&root)?
            && untracked == list_untracked(&root)?,
        "Git workspace changed during export; retry when the checkout is idle"
    );
    budget.charge_encoded(pack.len())?;
    snapshot.pack = STANDARD.encode(pack);
    let mut out = Vec::with_capacity(limit - budget.0);
    serde_json::to_writer(&mut out, &snapshot)?;
    debug_assert_eq!(out.len(), limit - budget.0);
    Ok(out)
}

// Count JSON bytes, including base64 padding, before allocating the payloads.
struct Budget(usize);

impl Budget {
    fn charge(&mut self, bytes: usize) -> io::Result<()> {
        self.0 = self.0.checked_sub(bytes).ok_or_else(|| io::Error::other(SIZE_ERROR))?;
        Ok(())
    }

    fn charge_encoded(&mut self, bytes: usize) -> io::Result<()> {
        self.charge(bytes.div_ceil(3) * 4)
    }

    fn raw_bytes(&self) -> usize {
        self.0 / 4 * 3
    }
}

impl Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.charge(bytes.len())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn import(data: &[u8], root: &Path) -> Result<PathBuf> {
    ensure!(data.len() <= MAX, "{SIZE_ERROR}");
    let snapshot: Snapshot = serde_json::from_slice(data).context("decode Git workspace snapshot")?;
    let oid_len = oid_len(&snapshot.object_format)?;
    validate_oid(&snapshot.head, oid_len)?;
    if !snapshot.cwd.is_empty() {
        validate_path(&snapshot.cwd)?;
    }
    let mut index = BTreeMap::new();
    for entry in &snapshot.index {
        validate_entry(entry, oid_len)?;
        ensure!(index.insert(entry.path.as_slice(), entry.oid.as_str()).is_none(), "duplicate Git index path");
    }
    let mut files = BTreeSet::new();
    for file in &snapshot.files {
        validate_path(&file.path)?;
        ensure!(files.insert(file.path.as_slice()), "duplicate workspace path");
        ensure!(
            file.data.is_some() || index.contains_key(file.path.as_slice()),
            "workspace path has no data or index blob"
        );
    }
    let pack = STANDARD.decode(&snapshot.pack).context("decode Git object pack")?;
    DirBuilder::new()
        .mode(0o700)
        .create(root)
        .with_context(|| format!("create new workspace at {}", root.display()))?;
    let result = restore(&snapshot, &pack, &index, root);
    if let Err(err) = result {
        if let Err(cleanup) = fs::remove_dir_all(root) {
            return Err(
                err.context(format!("also could not remove incomplete workspace {}: {cleanup}", root.display()))
            );
        }
        return Err(err);
    }
    Ok(root.join(as_path(&snapshot.cwd)))
}

fn restore(snapshot: &Snapshot, pack: &[u8], index: &BTreeMap<&[u8], &str>, root: &Path) -> Result<()> {
    let format = format!("--object-format={}", snapshot.object_format);
    command(root, true, &["init", "--quiet", "--template=", &format], None)?;
    command(root, true, &["index-pack", "--stdin", "--strict"], Some(pack))?;
    ensure!(
        line(&command(root, true, &["cat-file", "-t", &snapshot.head], None)?)? == b"commit",
        "Git HEAD is not a commit"
    );
    if let Some(branch) = &snapshot.branch {
        ensure!(branch.strip_prefix("refs/heads/").is_some_and(|name| !name.is_empty()), "invalid Git branch ref");
        command(root, true, &["check-ref-format", branch], None)?;
        command(root, true, &["update-ref", branch, &snapshot.head], None)?;
        command(root, true, &["symbolic-ref", "HEAD", branch], None)?;
    } else {
        command(root, true, &["update-ref", "--no-deref", "HEAD", &snapshot.head], None)?;
    }

    let mut entries = Vec::new();
    let mut objects = Vec::new();
    for entry in &snapshot.index {
        write!(entries, "{:o} {}\t", entry.mode, entry.oid)?;
        entries.extend_from_slice(&entry.path);
        entries.push(0);
        writeln!(objects, "{}", entry.oid)?;
    }
    let types = command(root, true, &["cat-file", "--batch-check=%(objecttype)"], Some(&objects))?;
    ensure!(
        records(&types, b'\n')?.eq(snapshot.index.iter().map(|_| b"blob".as_slice())),
        "invalid or missing Git index blob"
    );
    command(root, true, &["update-index", "-z", "--index-info"], Some(&entries))?;
    let restored = command(root, true, &["ls-files", "--stage", "-v", "-z"], None)?;
    let restored = parse_index(&restored, oid_len(&snapshot.object_format)?)?;
    ensure!(restored == snapshot.index, "Git did not restore the full index");

    // Only traverse directories created by this import, not pre-existing entries or symlinks.
    let mut dirs = BTreeSet::new();
    make_dirs(root, as_path(&snapshot.cwd), &mut dirs)?;
    let mut blobs = Blobs::open(root, true)?;
    for file in &snapshot.files {
        let path = as_path(&file.path);
        make_dirs(root, path.parent().context("missing workspace path parent")?, &mut dirs)?;
        let path = root.join(path);
        match file.kind {
            Kind::Regular { executable } => {
                let mut out = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .with_context(|| format!("create workspace file {}", path.display()))?;
                match &file.data {
                    Some(data) => out.write_all(&STANDARD.decode(data).context("decode workspace file")?)?,
                    None => blobs.read(index[file.path.as_slice()], |_, body| {
                        io::copy(body, &mut out)?;
                        Ok(())
                    })?,
                }
                if executable {
                    out.set_permissions(fs::Permissions::from_mode(0o700))?; // allow-exec-mode: migrated workspace file
                }
            }
            Kind::Symlink => {
                let bytes = match &file.data {
                    Some(data) => STANDARD.decode(data).context("decode workspace file")?,
                    None => blobs.read(index[file.path.as_slice()], |size, body| {
                        ensure!(size <= MAX as u64, "{SIZE_ERROR}");
                        read_bounded(body, MAX)
                    })?,
                };
                symlink(OsStr::from_bytes(&bytes), &path)
                    .with_context(|| format!("create workspace symlink {}", path.display()))?;
            }
        }
    }
    Ok(())
}

fn make_dirs(root: &Path, relative: &Path, dirs: &mut BTreeSet<PathBuf>) -> Result<()> {
    let mut path = PathBuf::new();
    for part in relative.components() {
        path.push(part);
        if dirs.insert(path.clone()) {
            let directory = root.join(&path);
            fs::create_dir(&directory)
                .with_context(|| format!("create workspace directory {}", directory.display()))?;
        }
    }
    Ok(())
}

fn as_path(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(bytes))
}

fn validate_path(path: &[u8]) -> Result<()> {
    ensure!(
        !path.contains(&0)
            && path.split(|&b| b == b'/').all(|part| {
                !part.is_empty() && part != b"." && part != b".." && !part.eq_ignore_ascii_case(b".git")
            }),
        "unsafe or unsupported Git workspace path: {:?}",
        as_path(path)
    );
    Ok(())
}

fn oid_len(format: &str) -> Result<usize> {
    match format {
        "sha1" => Ok(40),
        "sha256" => Ok(64),
        _ => bail!("unsupported Git object format"),
    }
}

fn validate_oid(oid: &str, len: usize) -> Result<()> {
    ensure!(
        oid.len() == len && oid.bytes().all(|b| b.is_ascii_hexdigit()) && oid.bytes().any(|b| b != b'0'),
        "invalid Git object ID"
    );
    Ok(())
}

fn validate_entry(entry: &Entry, len: usize) -> Result<()> {
    ensure!(
        matches!(entry.mode, 0o100644 | 0o100755 | 0o120000),
        "cannot move a Git submodule or unsupported index entry"
    );
    validate_path(&entry.path)?;
    validate_oid(&entry.oid, len)
}

fn line(out: &[u8]) -> Result<&[u8]> {
    out.strip_suffix(b"\n").context("unterminated Git output")
}

fn records(out: &[u8], delimiter: u8) -> Result<impl Iterator<Item = &[u8]>> {
    let body =
        if out.is_empty() { out } else { out.strip_suffix(&[delimiter]).context("unterminated Git record list")? };
    Ok(body.split(move |&b| b == delimiter).take(if out.is_empty() { 0 } else { usize::MAX }))
}

fn list_index(root: &Path) -> Result<Vec<u8>> {
    command(root, false, &["ls-files", "--stage", "-v", "-z"], None)
}

fn list_untracked(root: &Path) -> Result<Vec<u8>> {
    command(root, false, &["ls-files", "--others", "--exclude-standard", "-z"], None)
}

fn parse_index(data: &[u8], oid_len: usize) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for record in records(data, 0)? {
        let tab = record.iter().position(|&b| b == b'\t').context("invalid Git index output")?;
        let fields = std::str::from_utf8(&record[..tab])?.split(' ').collect::<Vec<_>>();
        ensure!(fields.len() == 4, "invalid Git index output");
        ensure!(fields[3] == "0", "cannot move a Git checkout with unmerged paths");
        ensure!(fields[0] == "H", "cannot move a Git checkout with skip-worktree or assume-unchanged paths");
        let entry = Entry {
            path: record[tab + 1..].to_vec(),
            mode: u32::from_str_radix(fields[1], 8)?,
            oid: fields[2].to_owned(),
        };
        validate_entry(&entry, oid_len)?;
        entries.push(entry);
    }
    Ok(entries)
}

fn check_intent_to_add(root: &Path, head: &str) -> Result<()> {
    let diff = |ita| {
        command(
            root,
            false,
            &[
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "-z",
                ita,
                head,
                "--",
            ],
            None,
        )
    };
    ensure!(
        diff("--ita-visible-in-index")? == diff("--ita-invisible-in-index")?,
        "cannot move a Git checkout with intent-to-add paths; stage or unstage them first"
    );
    Ok(())
}

fn check_state(root: &Path) -> Result<()> {
    let raw = command(root, false, &["rev-parse", "--absolute-git-dir"], None)?;
    let dir = as_path(line(&raw)?);
    for name in [
        "MERGE_HEAD",
        "MERGE_AUTOSTASH",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
        "BISECT_START",
        "index.lock",
    ] {
        match dir.join(name).symlink_metadata() {
            Ok(_) => bail!("cannot move a Git checkout with an operation in progress ({name})"),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

fn read_head(root: &Path) -> Result<(String, Option<String>)> {
    let raw = command(root, false, &["rev-parse", "--verify", "HEAD^{commit}"], None)
        .context("cannot move a Git checkout without a commit at HEAD")?;
    let head = std::str::from_utf8(line(&raw)?)?.to_owned();
    let branch = git(root, false).args(["symbolic-ref", "--quiet", "HEAD"]).output()?;
    let branch = if branch.status.code() == Some(1) {
        None
    } else {
        Some(String::from_utf8(line(&checked(branch, "symbolic-ref")?)?.to_vec())?)
    };
    Ok((head, branch))
}

fn read_file(
    root: &Path,
    path: &[u8],
    oid: Option<&str>,
    blobs: &mut Blobs,
    budget: &mut Budget,
    comma: bool,
) -> Result<Option<File>> {
    let path = as_path(path);
    let mut current = root.to_path_buf();
    let mut components = path.components().peekable();
    while let Some(part) = components.next() {
        current.push(part);
        let meta = match current.symlink_metadata() {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).with_context(|| format!("inspect {}", current.display())),
        };
        if components.peek().is_some() {
            if !meta.is_dir() {
                return Ok(None);
            }
            continue;
        }
        if meta.is_dir() {
            return Ok(None);
        }
        let file = if meta.is_symlink() {
            let target = fs::read_link(&current)?;
            let target = target.as_os_str().as_bytes();
            snapshot_file(
                path,
                Kind::Symlink,
                (io::Cursor::new(target), target.len() as u64),
                oid,
                blobs,
                budget,
                comma,
            )?
        } else {
            ensure!(meta.is_file(), "unsupported workspace file type: {}", current.display());
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&current)
                .with_context(|| format!("open workspace file {}", current.display()))?;
            let meta = file.metadata()?;
            ensure!(meta.is_file(), "workspace file changed type: {}", current.display());
            let kind = Kind::Regular { executable: meta.permissions().mode() & 0o100 != 0 };
            snapshot_file(path, kind, (file, meta.len()), oid, blobs, budget, comma)?
        };
        return Ok(Some(file));
    }
    bail!("empty workspace path")
}

fn snapshot_file(
    path: &Path,
    kind: Kind,
    (mut source, size): (impl Read + Seek, u64),
    oid: Option<&str>,
    blobs: &mut Blobs,
    budget: &mut Budget,
    comma: bool,
) -> Result<File> {
    let reuse = if let Some(oid) = oid { blobs.matches(oid, size, &mut source)? } else { false };
    let mut file = File { path: path.as_os_str().as_bytes().to_vec(), kind, data: (!reuse).then(String::new) };
    budget.charge(usize::from(comma))?;
    serde_json::to_writer(&mut *budget, &file)?;
    if !reuse {
        let max = budget.raw_bytes();
        ensure!(size <= max as u64, "{SIZE_ERROR}: {}", path.display());
        if oid.is_some() {
            source.rewind()?;
        }
        let bytes = read_bounded(source, max).with_context(|| format!("read workspace file {}", path.display()))?;
        budget.charge_encoded(bytes.len())?;
        file.data = Some(STANDARD.encode(bytes));
    }
    Ok(file)
}

fn read_bounded(mut reader: impl Read, max: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let read_len = buf.len().min(max - bytes.len() + 1);
        let n = match reader.read(&mut buf[..read_len]) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            return Ok(bytes);
        }
        let len = bytes.len() + n;
        ensure!(len <= max, "{SIZE_ERROR}");
        if len > bytes.capacity() {
            bytes.reserve_exact((bytes.capacity() * 2).max(len).min(max) - bytes.len());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
}

fn git(root: &Path, importing: bool) -> Command {
    let mut cmd = Command::new("git");
    // Explicit paths, not caller overrides like GIT_INDEX_FILE, must determine what is moved.
    for (key, _) in std::env::vars_os() {
        if key.as_bytes().starts_with(b"GIT_") {
            cmd.env_remove(key);
        }
    }
    if importing {
        cmd.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
    }
    cmd.current_dir(root)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "gc.auto=0"]);
    cmd
}

fn command(root: &Path, importing: bool, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    command_with_limit(root, importing, args, input, MAX)
}

fn command_with_limit(
    root: &Path,
    importing: bool,
    args: &[&str],
    input: Option<&[u8]>,
    max: usize,
) -> Result<Vec<u8>> {
    let mut child = git(root, importing)
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take().context("missing Git stdout")?;
    let stderr = child.stderr.take().context("missing Git stderr")?;
    std::thread::scope(|scope| {
        let writer = input.zip(stdin).map(|(input, mut stdin)| scope.spawn(move || stdin.write_all(input)));
        let errors = scope.spawn(move || -> io::Result<Vec<u8>> {
            let mut prefix = stderr.take(8192);
            let mut bytes = Vec::new();
            prefix.read_to_end(&mut bytes)?;
            io::copy(&mut prefix.into_inner(), &mut io::sink())?;
            Ok(bytes)
        });
        let stdout = read_bounded(stdout, max).with_context(|| format!("read git {} output", args[0]));
        if stdout.is_err() {
            let _ = child.kill();
        }
        let status = child.wait();
        let stderr = errors.join().map_err(|_| anyhow::anyhow!("Git stderr reader panicked"))?;
        let written = writer.map(|writer| writer.join());
        let out = checked(Output { status: status?, stdout: stdout?, stderr: stderr? }, args[0])?;
        if let Some(written) = written {
            written.map_err(|_| anyhow::anyhow!("Git stdin writer panicked"))??;
        }
        Ok(out)
    })
}

fn checked(out: Output, action: &str) -> Result<Vec<u8>> {
    ensure!(out.status.success(), "git {action} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(out.stdout)
}

struct Blobs {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Blobs {
    fn open(root: &Path, importing: bool) -> Result<Self> {
        let mut child = git(root, importing)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().context("missing Git cat-file stdin")?;
        let output = BufReader::new(child.stdout.take().context("missing Git cat-file stdout")?);
        Ok(Self { child, input, output })
    }

    fn read<T>(&mut self, oid: &str, consume: impl FnOnce(u64, &mut dyn Read) -> Result<T>) -> Result<T> {
        writeln!(self.input, "{oid}")?;
        let mut header = String::new();
        (&mut self.output).take(128).read_line(&mut header)?;
        ensure!(header.ends_with('\n'), "invalid Git blob header");
        let mut fields = header.split_whitespace();
        ensure!(fields.next() == Some(oid) && fields.next() == Some("blob"), "missing Git blob {oid}");
        let size: u64 = fields.next().context("missing Git blob length")?.parse()?;
        let mut body = (&mut self.output).take(size);
        let result = consume(size, &mut body)?;
        io::copy(&mut body, &mut io::sink())?;
        ensure!(body.limit() == 0, "truncated Git blob {oid}");
        let mut delimiter = [0];
        self.output.read_exact(&mut delimiter)?;
        ensure!(delimiter == *b"\n", "invalid Git blob delimiter");
        Ok(result)
    }

    fn matches(&mut self, oid: &str, size: u64, source: &mut impl Read) -> Result<bool> {
        self.read(oid, |blob_size, blob| {
            if blob_size != size {
                return Ok(false);
            }
            let (mut expected, mut actual) = ([0; 8192], [0; 8192]);
            loop {
                let n = blob.read(&mut expected)?;
                if n == 0 {
                    return Ok(source.read(&mut actual[..1])? == 0);
                }
                match source.read_exact(&mut actual[..n]) {
                    Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
                    result => result?,
                }
                if actual[..n] != expected[..n] {
                    return Ok(false);
                }
            }
        })
    }
}

impl Drop for Blobs {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_testutil::{repo, sh, tmp};

    #[test]
    fn moves_history_and_both_layers_of_dirty_state_without_writing_source() -> Result<()> {
        let source = repo();
        sh(&source, &["checkout", "-qb", "topic/move"]);
        fs::write(source.join(".gitignore"), "ignored\n")?;
        fs::create_dir(source.join("sub"))?;
        fs::write(source.join("sub/tracked"), b"committed\n")?;
        sh(&source, &["add", "."]);
        sh(&source, &["commit", "-qm", "second"]);
        fs::write(source.join("a.txt"), b"staged\0binary\n")?;
        sh(&source, &["add", "a.txt"]);
        fs::write(source.join("a.txt"), b"unstaged\0bytes\n")?;
        sh(&source, &["rm", "b.txt"]);
        fs::remove_file(source.join("sub/tracked"))?;
        fs::write(source.join("sub/ignored"), b"do not transfer")?;
        let raw_name = Path::new("sub/untracked\n\t");
        fs::write(source.join(raw_name), b"untracked")?;
        fs::set_permissions(source.join(raw_name), fs::Permissions::from_mode(0o700))?; // allow-exec-mode: git migration test, not executed
        symlink("../../outside", source.join("sub/link"))?;

        let before = fs::read(source.join(".git/index"))?;
        let bytes = export(&source.join("sub"))?;
        assert_eq!(before, fs::read(source.join(".git/index"))?);
        let dest = tmp();
        let root = dest.join("workspace");
        assert_eq!(import(&bytes, &root)?, root.join("sub"));
        assert_eq!(sh(&root, &["symbolic-ref", "HEAD"]).trim(), "refs/heads/topic/move");
        assert_eq!(sh(&root, &["rev-list", "HEAD"]), sh(&source, &["rev-list", "HEAD"]));
        assert_eq!(
            sh(&root, &["status", "--porcelain=v1", "-uall"]),
            sh(&source, &["status", "--porcelain=v1", "-uall"])
        );
        assert_eq!(sh(&root, &["show", ":a.txt"]).as_bytes(), b"staged\0binary\n");
        assert_eq!(fs::read(root.join("a.txt"))?, b"unstaged\0bytes\n");
        assert_eq!(fs::read(root.join(raw_name))?, b"untracked");
        assert_ne!(root.join(raw_name).metadata()?.permissions().mode() & 0o100, 0);
        assert_eq!(fs::read_link(root.join("sub/link"))?, Path::new("../../outside"));
        assert!(!root.join("sub/ignored").exists());
        Ok(())
    }

    #[test]
    fn export_enforces_the_workspace_budget_while_reading_files_and_pack() -> Result<()> {
        let source = repo();
        let clean = export(&source)?;
        assert_eq!(export_with_limit(&source, clean.len())?.len(), clean.len());
        let err = export_with_limit(&source, clean.len() - 1).unwrap_err();
        assert!(err.to_string().contains("pack-objects"), "{err:#}");
        assert!(format!("{err:#}").contains(SIZE_ERROR));

        let first = source.join("new-a");
        let second = source.join("new-b");
        let dirty = [0; 8192];
        fs::write(&first, dirty)?;
        let limit = export(&source)?.len();
        fs::write(&second, dirty)?;
        let err = export_with_limit(&source, limit).unwrap_err();
        assert!(err.to_string().contains("new-b"), "{err:#}");
        assert!(format!("{err:#}").contains(SIZE_ERROR));
        fs::remove_file(first)?;
        assert_eq!(export_with_limit(&source, limit)?.len(), limit);

        OpenOptions::new().write(true).open(&second)?.set_len(10 * limit as u64)?;
        let err = export_with_limit(&source, limit).unwrap_err();
        assert!(err.to_string().contains("new-b"), "{err:#}");
        assert!(format!("{err:#}").contains(SIZE_ERROR));
        Ok(())
    }

    #[test]
    fn moves_detached_head_and_empty_index() -> Result<()> {
        let source = repo();
        sh(&source, &["checkout", "--detach"]);
        sh(&source, &["rm", "a.txt", "b.txt"]);
        fs::create_dir(source.join("empty"))?;
        let bytes = export(&source.join("empty"))?;
        let dest = tmp();
        let root = dest.join("workspace");
        assert_eq!(import(&bytes, &root)?, root.join("empty"));
        assert!(root.join("empty").is_dir());
        assert_eq!(read_head(&root)?, read_head(&source)?);
        assert!(list_index(&root)?.is_empty());
        Ok(())
    }

    #[test]
    fn rejects_existing_destination_and_unsafe_paths() -> Result<()> {
        let source = repo();
        let bytes = export(&source)?;
        let dest = tmp();
        let root = dest.join("workspace");
        fs::create_dir(&root)?;
        fs::write(root.join("keep"), b"existing")?;
        assert!(import(&bytes, &root).is_err());
        assert_eq!(fs::read(root.join("keep"))?, b"existing");

        let new_root = dest.join("new");
        for path in [b"../outside".as_slice(), b".git/config", b"/absolute", b"x//y", b"a/./b"] {
            let mut snapshot: Snapshot = serde_json::from_slice(&bytes)?;
            snapshot.files[0].path = path.to_vec();
            assert!(import(&serde_json::to_vec(&snapshot)?, &new_root).is_err());
            assert!(!new_root.exists());
        }
        let mut snapshot: Snapshot = serde_json::from_slice(&bytes)?;
        snapshot.files.extend([
            File {
                path: b"link".to_vec(),
                kind: Kind::Symlink,
                data: Some(STANDARD.encode(root.as_os_str().as_bytes())),
            },
            File {
                path: b"link/write".to_vec(),
                kind: Kind::Regular { executable: false },
                data: Some(STANDARD.encode(b"outside")),
            },
        ]);
        assert!(import(&serde_json::to_vec(&snapshot)?, &new_root).is_err());
        assert!(!new_root.exists());
        assert!(!root.join("write").exists());
        Ok(())
    }

    #[test]
    fn rejects_unsupported_index_and_in_progress_operations() -> Result<()> {
        let source = repo();
        fs::write(source.join("new"), b"content")?;
        sh(&source, &["add", "-N", "new"]);
        assert!(export(&source).err().context("accepted intent-to-add")?.to_string().contains("intent-to-add"));
        sh(&source, &["reset", "--", "new"]);
        sh(&source, &["update-index", "--skip-worktree", "a.txt"]);
        assert!(export(&source).err().context("accepted skip-worktree")?.to_string().contains("skip-worktree"));
        sh(&source, &["update-index", "--no-skip-worktree", "a.txt"]);
        fs::write(source.join(".git/MERGE_HEAD"), sh(&source, &["rev-parse", "HEAD"]))?;
        assert!(export(&source).err().context("accepted merge-in-progress")?.to_string().contains("MERGE_HEAD"));
        Ok(())
    }
}
