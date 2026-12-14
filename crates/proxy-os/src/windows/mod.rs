#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::sync::{Arc, Mutex};

#[cfg(target_os = "windows")]
use crate::error::OsProxyError;
#[cfg(target_os = "windows")]
use crate::model::snapshot::ProxySnapshot;

#[cfg(target_os = "windows")]
mod adapter;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod command;
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
mod inet;
mod route;

#[cfg(target_os = "windows")]
pub use command::{CommandRunner, RealCommandRunner};
#[cfg(target_os = "windows")]
pub use inet::wininet::{RealWinInetStore, WinInetStore};
#[cfg(target_os = "windows")]
pub use route::adapter::{interface_alias_exists, WindowsTunnelRouteAdapter};

#[cfg(target_os = "windows")]
pub struct WindowsProxyAdapter {
    pub managed_services: Vec<String>,
    pub manage_user_proxy: bool,
    pub manage_winhttp: bool,
    snapshot_path: Option<PathBuf>,
    pub(crate) saved_snapshot: Mutex<Option<ProxySnapshot>>,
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
        let saved_snapshot = load_snapshot(snapshot_path.as_deref());
        Self {
            managed_services,
            manage_user_proxy,
            manage_winhttp,
            snapshot_path,
            saved_snapshot: Mutex::new(saved_snapshot),
            wininet,
            runner,
        }
    }

    pub(crate) fn capture_snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        let (wininet_snapshot, user_layer) = if self.manage_user_proxy {
            let snapshot = self.wininet.read()?;
            let layer = inet::wininet::layer_status_from_snapshot(&snapshot);
            (Some(snapshot), Some(layer))
        } else {
            (None, None)
        };

        let winhttp_snapshot = if self.manage_winhttp {
            Some(inet::winhttp::show_proxy(self.runner.as_ref())?)
        } else {
            None
        };

        Ok(ProxySnapshot {
            http: user_layer
                .as_ref()
                .map(|layer| inet::wininet::endpoint_snapshot_from_status(&layer.http))
                .unwrap_or_else(crate::model::snapshot::ProxyEndpointSnapshot::disabled),
            https: user_layer
                .as_ref()
                .map(|layer| inet::wininet::endpoint_snapshot_from_status(&layer.https))
                .unwrap_or_else(crate::model::snapshot::ProxyEndpointSnapshot::disabled),
            socks: user_layer
                .as_ref()
                .map(|layer| inet::wininet::endpoint_snapshot_from_status(&layer.socks))
                .unwrap_or_else(crate::model::snapshot::ProxyEndpointSnapshot::disabled),
            bypass: wininet_snapshot
                .as_ref()
                .map(|snapshot| inet::wininet::parse_bypass_list(&snapshot.proxy_override))
                .unwrap_or_default(),
            managed_services: None,
            wininet: wininet_snapshot,
            winhttp: winhttp_snapshot,
        })
    }

    /// Ensures the pre-Fracture baseline snapshot exists on disk before any OS mutation,
    /// without holding the snapshot mutex across registry or filesystem I/O.
    pub(crate) fn ensure_baseline_snapshot_saved(&self) -> Result<(), OsProxyError> {
        let has_saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?
            .is_some();
        if has_saved {
            return Ok(());
        }

        let snapshot = self.capture_snapshot()?;
        if self.manage_user_proxy || self.manage_winhttp {
            if let Some(path) = &self.snapshot_path {
                write_snapshot(path, &snapshot)?;
            }
        }

        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;
        if saved.is_none() {
            *saved = Some(snapshot);
        }
        Ok(())
    }

    /// Commits the exact applied loopback endpoint ONLY after OS proxy mutation succeeded,
    /// writing to disk outside the mutex and updating memory only after disk write succeeds.
    pub(crate) fn commit_applied_endpoint(
        &self,
        host: &str,
        port: u16,
    ) -> Result<(), OsProxyError> {
        let Some(mut candidate) = self.saved_snapshot()? else {
            return Ok(());
        };
        let applied = crate::model::snapshot::ProxyEndpointSnapshot {
            enabled: true,
            host: Some(host.to_string()),
            port: Some(port),
        };
        let Some(wininet) = candidate.wininet.as_mut() else {
            return Ok(());
        };
        if wininet.applied_endpoint.as_ref() == Some(&applied) {
            return Ok(());
        }
        wininet.applied_endpoint = Some(applied);
        if let Some(path) = &self.snapshot_path {
            write_snapshot(path, &candidate)?;
        }
        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;
        *saved = Some(candidate);
        Ok(())
    }

    pub fn saved_snapshot(&self) -> Result<Option<ProxySnapshot>, OsProxyError> {
        self.saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))
            .map(|saved| saved.clone())
    }

    /// Removes the persisted file first; memory is cleared only once the file is gone.
    pub(crate) fn clear_saved_snapshot(&self) -> Result<(), OsProxyError> {
        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;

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

        *saved = None;
        Ok(())
    }

    pub(crate) fn restore_layers(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        let mut errors = Vec::new();
        let mut attempted = 0u32;

        if self.manage_user_proxy {
            if let Some(wininet_snapshot) = &snapshot.wininet {
                attempted += 1;
                if let Err(error) = self.wininet.restore(wininet_snapshot) {
                    errors.push(format!("wininet: {error}"));
                }
            }
        }

        if self.manage_winhttp {
            if let Some(winhttp_snapshot) = &snapshot.winhttp {
                attempted += 1;
                if let Err(error) = inet::winhttp::restore(self.runner.as_ref(), winhttp_snapshot) {
                    errors.push(format!("winhttp: {error}"));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else if attempted > 0 && errors.len() == attempted as usize {
            Err(OsProxyError::RestoreFailed(errors.join("; ")))
        } else {
            Ok(())
        }
    }

    pub(crate) fn reset_layers_best_effort(&self) -> Result<(), OsProxyError> {
        let mut errors = Vec::new();
        let mut attempted = 0u32;

        if self.manage_user_proxy {
            attempted += 1;
            if let Err(error) = self.wininet.disable() {
                errors.push(format!("wininet: {error}"));
            }
        }

        if self.manage_winhttp {
            attempted += 1;
            if let Err(error) = inet::winhttp::reset_proxy(self.runner.as_ref()) {
                errors.push(format!("winhttp: {error}"));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else if errors.len() == attempted as usize {
            Err(OsProxyError::RestoreFailed(errors.join("; ")))
        } else {
            Ok(())
        }
    }
}

#[cfg(target_os = "windows")]
fn load_snapshot(path: Option<&Path>) -> Option<ProxySnapshot> {
    let path = path?;
    let contents = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&contents).ok()
}

#[cfg(target_os = "windows")]
fn write_snapshot(path: &Path, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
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
    std::fs::write(path, json).map_err(|error| {
        OsProxyError::OperationFailed(format!(
            "failed to write snapshot to {}: {error}",
            path.display()
        ))
    })
}
