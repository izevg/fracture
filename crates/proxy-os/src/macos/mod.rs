use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::error::OsProxyError;
use crate::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};

mod adapter;
mod command;
mod net;

pub use command::{CommandRunner, RealCommandRunner};
pub use net::route::MacOsTunnelRouteAdapter;

pub struct MacOsProxyAdapter {
    pub managed_services: Vec<String>,
    runner: Arc<dyn CommandRunner>,
    pub(crate) saved_snapshot: Mutex<Option<ProxySnapshot>>,
    snapshot_path: Option<PathBuf>,
}

impl MacOsProxyAdapter {
    pub fn new(managed_services: Vec<String>, snapshot_path: Option<PathBuf>) -> Self {
        Self::with_runner(managed_services, Arc::new(RealCommandRunner), snapshot_path)
    }

    pub fn with_runner(
        managed_services: Vec<String>,
        runner: Arc<dyn CommandRunner>,
        snapshot_path: Option<PathBuf>,
    ) -> Self {
        let saved_snapshot = load_snapshot(snapshot_path.as_deref());
        Self {
            managed_services,
            runner,
            saved_snapshot: Mutex::new(saved_snapshot),
            snapshot_path,
        }
    }

    pub(crate) fn capture_snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        let networksetup = net::networksetup::NetworkSetup::new(self.runner.as_ref());
        let mut managed_services = Vec::with_capacity(self.managed_services.len());

        for service in &self.managed_services {
            managed_services.push(networksetup.capture_service_snapshot(service)?);
        }

        let (http, https, socks, bypass) = if let Some(first) = managed_services.first() {
            (
                first.http.clone(),
                first.https.clone(),
                first.socks.clone(),
                first.bypass.clone(),
            )
        } else {
            (
                ProxyEndpointSnapshot::disabled(),
                ProxyEndpointSnapshot::disabled(),
                ProxyEndpointSnapshot::disabled(),
                Vec::new(),
            )
        };

        Ok(ProxySnapshot {
            http,
            https,
            socks,
            bypass,
            managed_services: Some(managed_services),
            wininet: None,
            winhttp: None,
        })
    }

    pub(crate) fn ensure_snapshot_saved(&self) -> Result<(), OsProxyError> {
        let mut saved = self
            .saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))?;

        if saved.is_some() {
            return Ok(());
        }

        let snapshot = self.capture_snapshot()?;

        if let Some(path) = &self.snapshot_path {
            write_snapshot(path, &snapshot)?;
        }

        *saved = Some(snapshot);
        Ok(())
    }

    pub(crate) fn saved_snapshot(&self) -> Result<Option<ProxySnapshot>, OsProxyError> {
        self.saved_snapshot
            .lock()
            .map_err(|_| OsProxyError::OperationFailed("snapshot lock poisoned".into()))
            .map(|saved| saved.clone())
    }

    /// Removes the persisted file first; memory is cleared only once the file is
    /// gone, so a failure never reports "forgotten" while a stale file remains.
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
}

fn load_snapshot(path: Option<&Path>) -> Option<ProxySnapshot> {
    let path = path?;
    let contents = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&contents).ok()
}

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
