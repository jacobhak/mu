//! Where a session's process listens: its socket, beside its owner record (`<profile home>/run/<id>.sock`,
//! mode 0600 in a 0700 directory). Every process that hosts a session listens, so any UI can observe it.

use super::list::id_of;
use mu_common::paths;
use std::path::{Path, PathBuf};
use tokio::net::UnixListener;

/// `sun_path` holds 104 bytes on macOS (108 on Linux), the terminating NUL included.
const MAX_SOCKET_PATH: usize = 100;

pub fn socket_path(session: &Path) -> Result<PathBuf, String> {
    let id = id_of(session);
    let path = paths::profile_home().join("run").join(format!("{id}.sock"));
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(format!(
            "the socket path is too long for a Unix socket ({MAX_SOCKET_PATH} bytes at most): {}",
            path.display()
        ));
    }
    Ok(path)
}

/// Binds the socket of `session`, private from the start, and returns it with its path. A stale file from a
/// process that died is replaced: nobody holds the session's lock, so it is ours. The caller removes the
/// socket it replaces.
pub fn bind(session: &Path) -> Result<(PathBuf, UnixListener), String> {
    let path = socket_path(session)?;
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    mu_common::fs::create_private_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&path);
    // The socket is born 0600 so it is never reachable between bind and chmod.
    let listener = mu_common::fs::with_umask(0o077, || UnixListener::bind(&path))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok((path, listener))
}
