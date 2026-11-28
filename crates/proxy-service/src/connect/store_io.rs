//! Overlay store and probe-config files. canon.connect-carousel C6.
//!
//! Blocking FS work runs on `spawn_blocking`; writes are atomic (tmp + rename) and
//! owner-only because the probe config carries the server identity.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use proxy_core::consts::service::OVERLAY_STORE_FILE_NAME;
use proxy_core::xray::connect::{OverlayStore, OverlayStoreError};
use proxy_core::{IpcErrorKind, ProxyError};

/// Probe-core config file name inside the state dir.
pub const PROBE_CONFIG_FILE_NAME: &str = "probe-config.json";

pub fn store_path(state_dir: &Path) -> PathBuf {
    state_dir.join(OVERLAY_STORE_FILE_NAME)
}

fn io_error(code: &'static str, error: impl std::fmt::Display) -> ProxyError {
    ProxyError::new(IpcErrorKind::Io, code, format!("{code}: {error}"))
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_private(path: &Path) -> std::io::Result<fs::File> {
    fs::File::create(path)
}

/// Atomic owner-only write: tmp file in the same directory, fsync, rename.
pub(crate) fn write_private_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = create_private(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Loads the store; the flag says whether the file may be overwritten.
///
/// A missing or unreadable file is an empty, writable store (the carousel then
/// runs in full); it is never a connect failure. A store written by a newer
/// version (`UnsupportedVersion`) is used as empty but must NOT be overwritten.
pub async fn load(state_dir: &Path) -> (OverlayStore, bool) {
    let path = store_path(state_dir);
    let read = tokio::task::spawn_blocking(move || fs::read_to_string(path)).await;
    match read {
        Ok(Ok(json)) => match OverlayStore::from_json(&json) {
            Ok(store) => (store, true),
            Err(error @ OverlayStoreError::UnsupportedVersion { .. }) => {
                tracing::warn!(error = %error, "connect overlay store has a newer version; ignoring it and leaving the file alone");
                (OverlayStore::default(), false)
            }
            Err(error) => {
                tracing::warn!(error = %error, "connect overlay store unreadable; starting empty");
                (OverlayStore::default(), true)
            }
        },
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            (OverlayStore::default(), true)
        }
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "connect overlay store not readable; starting empty");
            (OverlayStore::default(), true)
        }
        Err(_) => (OverlayStore::default(), true),
    }
}

pub async fn save(state_dir: &Path, store: &OverlayStore) -> Result<(), ProxyError> {
    let json = store.to_json_pretty()?;
    let path = store_path(state_dir);
    tokio::task::spawn_blocking(move || write_private_atomic(&path, json.as_bytes()))
        .await
        .map_err(|error| io_error("connect.store_worker", error))?
        .map_err(|error| io_error("connect.store_write", error))
}

/// The probe-core config on disk. It holds the server identity, so it is removed
/// when this guard drops: normal end, error, or the connect being cancelled.
pub(crate) struct ProbeConfigFile {
    path: PathBuf,
}

impl ProbeConfigFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ProbeConfigFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Writes the probe-core config.
pub(crate) async fn write_probe_config(
    state_dir: &Path,
    config: &serde_json::Value,
) -> Result<ProbeConfigFile, ProxyError> {
    let path = state_dir.join(PROBE_CONFIG_FILE_NAME);
    let bytes =
        serde_json::to_vec(config).map_err(|error| io_error("connect.probe_config", error))?;
    let target = path.clone();
    // Guard first: a write that fails half-way must not leave a file behind either.
    let file = ProbeConfigFile { path };
    tokio::task::spawn_blocking(move || write_private_atomic(&target, &bytes))
        .await
        .map_err(|error| io_error("connect.probe_config_worker", error))?
        .map_err(|error| io_error("connect.probe_config_write", error))?;
    Ok(file)
}

/// Removes a probe-core config left behind by a crashed run. The file holds the
/// server identity, so startup never leaves it on disk.
pub async fn remove_stale_probe_config(state_dir: &Path) {
    let path = state_dir.join(PROBE_CONFIG_FILE_NAME);
    let removed = tokio::task::spawn_blocking(move || fs::remove_file(path)).await;
    if let Ok(Err(error)) = removed {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error, "stale probe config not removed");
        }
    }
}
