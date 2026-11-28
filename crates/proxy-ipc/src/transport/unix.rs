//! Unix domain socket listener and client.

use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{UnixListener, UnixStream};

use crate::error::IpcError;
use crate::paths;
use crate::paths::env::{read_env, FRACTURE_SOCKET_GROUP, LEGACY_SOCKET_GROUP};

/// Unix domain socket listener for IPC connections.
pub struct PlatformListener {
    inner: UnixListener,
    path: String,
}

impl PlatformListener {
    /// Binds a Unix domain socket at the given path.
    ///
    /// Removes a stale socket file before binding. After bind, attempts to set
    /// mode [`paths::SOCKET_MODE`]. Production deployments should run the service as root (or
    /// another privileged user) so the socket can live under `/var/run` with
    /// group-writable permissions for the tray process.
    pub async fn bind(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or_else(|| IpcError::InvalidFrame("socket path is not valid UTF-8".into()))?
            .to_string();

        if path.exists() {
            std::fs::remove_file(path)?;
        }

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        let listener = UnixListener::bind(path)?;
        set_socket_group_from_env(path)?;
        set_socket_mode(path, paths::SOCKET_MODE);

        Ok(Self {
            inner: listener,
            path: path_string,
        })
    }

    /// Accepts the next incoming connection.
    pub async fn accept(&self) -> Result<PlatformStream, IpcError> {
        let (stream, _) = self.inner.accept().await?;
        Ok(PlatformStream { inner: stream })
    }

    /// Returns the bound socket path.
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Connected Unix domain socket stream.
pub struct PlatformStream {
    pub(crate) inner: UnixStream,
}

impl PlatformStream {
    /// Connects to a Unix domain socket at the given path.
    pub async fn connect(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let stream = UnixStream::connect(path).await?;
        Ok(Self { inner: stream })
    }

    /// Peer uid from `SO_PEERCRED` / `LOCAL_PEERCRED`.
    pub(crate) fn peer_uid(&self) -> std::io::Result<u32> {
        Ok(self.inner.peer_cred()?.uid())
    }
}

impl std::ops::Deref for PlatformStream {
    type Target = UnixStream;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for PlatformStream {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl AsyncRead for PlatformStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for PlatformStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, std::io::Error>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), std::io::Error>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), std::io::Error>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Binds the default IPC listener for the current platform.
pub async fn bind_ipc_listener() -> Result<PlatformListener, IpcError> {
    PlatformListener::bind(paths::ipc_endpoint()).await
}

fn set_socket_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_mode(mode);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

fn set_socket_group_from_env(path: &Path) -> Result<(), IpcError> {
    let Some(group) = read_env(FRACTURE_SOCKET_GROUP, LEGACY_SOCKET_GROUP) else {
        return Ok(());
    };
    let group = group.trim();
    if group.is_empty() {
        return Ok(());
    }

    let gid = resolve_group_gid(group)?;
    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| IpcError::InvalidFrame("socket path contains NUL byte".into()))?;

    let result = unsafe { libc::chown(path.as_ptr(), u32::MAX, gid) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

fn resolve_group_gid(group: &str) -> Result<libc::gid_t, IpcError> {
    let group = std::ffi::CString::new(group)
        .map_err(|_| IpcError::InvalidFrame("socket group contains NUL byte".into()))?;
    let entry = unsafe { libc::getgrnam(group.as_ptr()) };
    if entry.is_null() {
        return Err(IpcError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "socket group not found",
        )));
    }

    Ok(unsafe { (*entry).gr_gid })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn bind_sets_socket_mode_from_const() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir
            .path()
            .join(proxy_core::consts::service::SOCKET_FILE_NAME);
        let _listener = PlatformListener::bind(&path).await.expect("bind");
        let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
        assert_eq!(mode, paths::SOCKET_MODE);
    }
}
