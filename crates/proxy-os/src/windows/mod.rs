#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "windows")]
use crate::error::OsProxyError;
#[cfg(target_os = "windows")]
use crate::model::adapter::SavedSnapshotState;
#[cfg(target_os = "windows")]
use crate::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot, WinInetSnapshot};

#[cfg(target_os = "windows")]
mod adapter;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod command;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod inet;
mod route;
#[cfg(all(target_os = "windows", test))]
mod tests;

#[cfg(target_os = "windows")]
pub use command::{CommandRunner, RealCommandRunner};
#[cfg(target_os = "windows")]
pub use inet::wininet::{RealWinInetStore, WinInetStore};
#[cfg(target_os = "windows")]
pub use route::adapter::{interface_alias_exists, WindowsTunnelRouteAdapter};

#[cfg(target_os = "windows")]
pub(crate) struct WinInetRollbackContext {
    pub(super) pre_attempt: WinInetSnapshot,
    pub(super) prior_snapshot: Option<ProxySnapshot>,
}

#[cfg(target_os = "windows")]
pub struct WindowsProxyAdapter {
    pub managed_services: Vec<String>,
    pub manage_user_proxy: bool,
    pub manage_winhttp: bool,
    snapshot_path: Option<PathBuf>,
    snapshot_io_lock: Mutex<()>,
    pub(crate) saved_snapshot: Mutex<SavedSnapshotState>,
    wininet: Arc<dyn WinInetStore>,
    runner: Arc<dyn CommandRunner>,
}

#[cfg(target_os = "windows")]
impl WindowsProxyAdapter {
    pub fn new(
        managed_services: Vec<String>,
        manage_winhttp: bool,
        snapshot_path: Option<PathBuf>,
    ) -> Self {
        // Services cannot safely write HKCU for the interactive user. The tray
        // creates a current-user adapter for WinINET; the service owns WinHTTP.
        Self::with_deps(
            managed_services,
            false,
            manage_winhttp,
            snapshot_path,
            Arc::new(RealWinInetStore),
            Arc::new(RealCommandRunner),
        )
    }

    pub fn for_current_user(snapshot_path: Option<PathBuf>) -> Self {
        Self::with_deps(
            Vec::new(),
            true,
            false,
            snapshot_path,
            Arc::new(RealWinInetStore),
            Arc::new(RealCommandRunner),
        )
    }

    pub fn with_deps(
        managed_services: Vec<String>,
        manage_user_proxy: bool,
        manage_winhttp: bool,
        snapshot_path: Option<PathBuf>,
        wininet: Arc<dyn WinInetStore>,
        runner: Arc<dyn CommandRunner>,
    ) -> Self {
        let saved_snapshot = load_snapshot_state(snapshot_path.as_deref());
        Self {
            managed_services,
            manage_user_proxy,
            manage_winhttp,
            snapshot_path,
            snapshot_io_lock: Mutex::new(()),
            saved_snapshot: Mutex::new(saved_snapshot),
            wininet,
            runner,
        }
    }

    pub(crate) fn capture_snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        let wininet_snapshot = if self.manage_user_proxy {
            Some(self.wininet.read()?)
        } else {
            None
        };
        self.build_snapshot_with_wininet(wininet_snapshot)
    }

    fn build_snapshot_with_wininet(
        &self,
        wininet_snapshot: Option<WinInetSnapshot>,
    ) -> Result<ProxySnapshot, OsProxyError> {
        let user_layer = wininet_snapshot
            .as_ref()
            .map(inet::wininet::layer_status_from_snapshot);

        let winhttp_snapshot = if self.manage_winhttp {
            Some(inet::winhttp::show_proxy(self.runner.as_ref())?)
        } else {
            None
        };

        Ok(ProxySnapshot {
            http: user_layer
                .as_ref()
                .map(|layer| inet::wininet::endpoint_snapshot_from_status(&layer.http))
                .unwrap_or_else(ProxyEndpointSnapshot::disabled),
            https: user_layer
                .as_ref()
                .map(|layer| inet::wininet::endpoint_snapshot_from_status(&layer.https))
                .unwrap_or_else(ProxyEndpointSnapshot::disabled),
            socks: user_layer
                .as_ref()
                .map(|layer| inet::wininet::endpoint_snapshot_from_status(&layer.socks))
                .unwrap_or_else(ProxyEndpointSnapshot::disabled),
            bypass: wininet_snapshot
                .as_ref()
                .map(|snapshot| inet::wininet::parse_bypass_list(&snapshot.proxy_override))
                .unwrap_or_default(),
            managed_services: None,
            wininet: wininet_snapshot,
            winhttp: winhttp_snapshot,
        })
    }

    fn prepare_staged_candidate(
        &self,
        pre_attempt: Option<&WinInetSnapshot>,
    ) -> Result<(ProxySnapshot, Option<ProxySnapshot>), OsProxyError> {
        match self.saved_snapshot_state_inner()? {
            SavedSnapshotState::Loaded(mut snapshot) => {
                if let (Some(wininet), Some(live)) = (snapshot.wininet.as_mut(), pre_attempt) {
                    let live_layer = inet::wininet::layer_status_from_snapshot(live);
                    reconcile_live_ownership(wininet, &live_layer);
                }
                let mut prior = (*snapshot).clone();
                if let Some(wininet) = prior.wininet.as_mut() {
                    wininet.pending_endpoint = None;
                }
                Ok((*snapshot, Some(prior)))
            }
            SavedSnapshotState::Absent => Ok((
                self.build_snapshot_with_wininet(pre_attempt.cloned())?,
                None,
            )),
            SavedSnapshotState::Unreadable(reason) => Err(OsProxyError::OperationFailed(format!(
                "refusing to overwrite unreadable proxy snapshot: {reason}"
            ))),
        }
    }

    /// Stages the pre-Fracture baseline and records `pending_endpoint` atomically on disk
    /// BEFORE mutating WinINET, reconciling any prior pending or legacy ownership against
    /// live HKCU so a retry or port change never drops ownership of the live proxy.
    pub(crate) fn stage_pending_endpoint(
        &self,
        host: &str,
        port: u16,
    ) -> Result<Option<WinInetRollbackContext>, OsProxyError> {
        let _io_guard = self
            .snapshot_io_lock
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot io lock poisoned".into()))?;
        let pre_attempt = if self.manage_user_proxy {
            Some(self.wininet.read()?)
        } else {
            None
        };
        let (mut candidate, prior_snapshot) =
            self.prepare_staged_candidate(pre_attempt.as_ref())?;
        if let Some(wininet) = candidate.wininet.as_mut() {
            wininet.pending_endpoint = Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some(host.to_string()),
                port: Some(port),
            });
        }
        if self.manage_user_proxy || self.manage_winhttp {
            if let Some(path) = &self.snapshot_path {
                write_snapshot_atomic(path, &candidate)?;
            }
        }
        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;
        *saved = SavedSnapshotState::Loaded(Box::new(candidate));
        Ok(pre_attempt.map(|pre_attempt| WinInetRollbackContext {
            pre_attempt,
            prior_snapshot,
        }))
    }

    pub(super) fn revert_staged_snapshot(
        &self,
        prior: Option<ProxySnapshot>,
    ) -> Result<(), OsProxyError> {
        let Some(prior) = prior else {
            return self.clear_saved_snapshot();
        };
        let _io_guard = self
            .snapshot_io_lock
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot io lock poisoned".into()))?;
        if let Some(path) = &self.snapshot_path {
            write_snapshot_atomic(path, &prior)?;
        }
        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;
        *saved = SavedSnapshotState::Loaded(Box::new(prior));
        Ok(())
    }

    /// Commits `applied_endpoint` and clears `pending_endpoint` atomically on disk ONLY
    /// after OS proxy mutation succeeded; cache updates only after disk write succeeds.
    pub(crate) fn commit_applied_endpoint(
        &self,
        host: &str,
        port: u16,
    ) -> Result<(), OsProxyError> {
        let _io_guard = self
            .snapshot_io_lock
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot io lock poisoned".into()))?;
        let SavedSnapshotState::Loaded(mut candidate) = self.saved_snapshot_state_inner()? else {
            return Ok(());
        };
        let applied = ProxyEndpointSnapshot {
            enabled: true,
            host: Some(host.to_string()),
            port: Some(port),
        };
        let Some(wininet) = candidate.wininet.as_mut() else {
            return Ok(());
        };
        wininet.applied_endpoint = Some(applied);
        wininet.pending_endpoint = None;
        if let Some(path) = &self.snapshot_path {
            write_snapshot_atomic(path, &candidate)?;
        }
        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;
        *saved = SavedSnapshotState::Loaded(candidate);
        Ok(())
    }

    pub(crate) fn saved_snapshot_state_inner(&self) -> Result<SavedSnapshotState, OsProxyError> {
        self.saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))
            .map(|saved| saved.clone())
    }

    pub(crate) fn saved_snapshot(&self) -> Result<Option<ProxySnapshot>, OsProxyError> {
        match self.saved_snapshot_state_inner()? {
            SavedSnapshotState::Loaded(snapshot) => Ok(Some(*snapshot)),
            SavedSnapshotState::Absent => Ok(None),
            SavedSnapshotState::Unreadable(reason) => Err(OsProxyError::OperationFailed(format!(
                "saved proxy snapshot is unreadable: {reason}"
            ))),
        }
    }

    /// Removes the persisted file outside the cache lock; memory is cleared only once the file is gone.
    pub(crate) fn clear_saved_snapshot(&self) -> Result<(), OsProxyError> {
        let _io_guard = self
            .snapshot_io_lock
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot io lock poisoned".into()))?;

        if let Some(path) = &self.snapshot_path {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(OsProxyError::SnapshotForgetFailed(format!(
                        "failed to remove snapshot {}: {error}",
                        path.display()
                    )));
                }
            }
        }

        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;
        *saved = SavedSnapshotState::Absent;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn reconcile_live_ownership(
    wininet: &mut WinInetSnapshot,
    live_layer: &crate::model::adapter::ProxyLayerStatus,
) {
    if let Some(prev_pending) = wininet.pending_endpoint.as_ref() {
        if let (true, Some(host), Some(port)) = (
            prev_pending.enabled,
            prev_pending.host.as_deref(),
            prev_pending.port,
        ) {
            if crate::model::adapter::layer_matches_strict_loopback(live_layer, host, port) {
                wininet.applied_endpoint = Some(prev_pending.clone());
            }
        }
        return;
    }

    // Legacy snapshots predate `applied_endpoint`/`pending_endpoint`. Materialize default
    // ownership before staging a new pending endpoint so legacy fallback is never lost.
    if wininet.applied_endpoint.is_none()
        && crate::model::adapter::layer_matches_strict_loopback(
            live_layer,
            proxy_core::consts::net::LOOPBACK_HOST,
            proxy_core::consts::net::DEFAULT_MIXED_PORT,
        )
    {
        wininet.applied_endpoint = Some(ProxyEndpointSnapshot {
            enabled: true,
            host: Some(proxy_core::consts::net::LOOPBACK_HOST.to_string()),
            port: Some(proxy_core::consts::net::DEFAULT_MIXED_PORT),
        });
    }
}

#[cfg(target_os = "windows")]
fn load_snapshot_state(path: Option<&Path>) -> SavedSnapshotState {
    let Some(path) = path else {
        return SavedSnapshotState::Absent;
    };
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return SavedSnapshotState::Absent;
        }
        Err(error) => {
            return SavedSnapshotState::Unreadable(format!(
                "failed to read snapshot {}: {error}",
                path.display()
            ));
        }
    };
    match serde_json::from_str::<ProxySnapshot>(&contents) {
        Ok(snapshot) => SavedSnapshotState::Loaded(Box::new(snapshot)),
        Err(error) => SavedSnapshotState::Unreadable(format!(
            "failed to parse snapshot {}: {error}",
            path.display()
        )),
    }
}

#[cfg(target_os = "windows")]
fn write_snapshot_atomic(path: &Path, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
    use std::io::Write;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            OsProxyError::OperationFailed(format!(
                "failed to create snapshot directory {}: {error}",
                parent.display()
            ))
        })?;
    }

    let json = serde_json::to_string_pretty(snapshot).map_err(|error| {
        OsProxyError::OperationFailed(format!("failed to serialize snapshot: {error}"))
    })?;
    let tmp = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&tmp).map_err(|error| {
        OsProxyError::OperationFailed(format!(
            "failed to create temp snapshot {}: {error}",
            tmp.display()
        ))
    })?;
    file.write_all(json.as_bytes()).map_err(|error| {
        OsProxyError::OperationFailed(format!(
            "failed to write temp snapshot {}: {error}",
            tmp.display()
        ))
    })?;
    file.sync_all().map_err(|error| {
        OsProxyError::OperationFailed(format!(
            "failed to sync temp snapshot {}: {error}",
            tmp.display()
        ))
    })?;
    drop(file);
    std::fs::rename(&tmp, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        OsProxyError::OperationFailed(format!(
            "failed to replace snapshot {}: {error}",
            path.display()
        ))
    })
}
