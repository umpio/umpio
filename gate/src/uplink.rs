//! The gate's vault socket on Apple, where a socket can only be published into a container:
//! The watcher keeps a few links open to the gate's uplink socket, and joins each, once
//! the gate writes on it, to the vault's socket under the env's name. Every connection the
//! vault client makes here takes one idle link; when either side closes, both do.

use std::path::Path;

use anyhow::{Context, Result};
use shared::hostdial::pool;
use tokio::net::UnixListener;

/// A listener on a new socket at `path`, made as root before the gate drops privileges and
/// given to `owner`.
pub fn listen(path: &Path, owner: Option<u32>) -> Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).with_context(|| format!("bind {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    if let Some(uid) = owner {
        std::os::unix::fs::chown(path, Some(uid), Some(uid))
            .with_context(|| format!("chown {}", path.display()))?;
    }
    Ok(listener)
}

/// Serve the vault client's connections on `local` over the links that come on `uplinks`.
pub async fn serve(local: UnixListener, uplinks: UnixListener) {
    let idle = pool(uplinks);
    loop {
        let Ok((mut conn, _)) = local.accept().await else {
            continue;
        };
        let idle = idle.clone();
        tokio::spawn(async move {
            // None: the client's connection closes unanswered, and the request fails closed.
            if let Some(mut link) = idle.take().await {
                let _ = tokio::io::copy_bidirectional(&mut conn, &mut link).await;
            }
        });
    }
}
