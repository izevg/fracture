use std::path::{Path, PathBuf};
use std::time::Duration;

use proxy_core::BypassEntry;
use proxy_os::model::adapter::SystemProxyAdapter;
use proxy_os::model::snapshot::ProxySnapshot;
use proxy_os::OsProxyError;

use crate::state::{AdapterBuild, AdapterHolder, SharedAdapter};

pub fn enabled_bypass_values(bypass: &[BypassEntry]) -> Vec<String> {
    bypass
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| entry.value.clone())
        .collect()
}

/// Why [`adapter_enable`] did not enable the OS proxy.
#[derive(Debug)]
pub enum EnableError {
    /// Shutdown began before (or while) the OS was touched.
    Cancelled,
    Os(OsProxyError),
}

fn worker_failed(what: &str) -> OsProxyError {
    OsProxyError::OperationFailed(format!("adapter {what} worker failed"))
}

/// Enables the OS proxy through the adapter gate. Refuses once shutdown began,
/// and undoes its own work if shutdown began while the OS call was in flight.
pub async fn adapter_enable(
    holder: SharedAdapter,
    snapshot_path: PathBuf,
    host: String,
    port: u16,
    bypass: Vec<String>,
) -> Result<(), EnableError> {
    tokio::task::spawn_blocking(move || {
        enable_blocking(&holder, &snapshot_path, &host, port, &bypass)
    })
    .await
    .unwrap_or_else(|_| Err(EnableError::Os(worker_failed("enable"))))
}

pub fn enable_blocking(
    holder: &AdapterHolder,
    snapshot_path: &Path,
    host: &str,
    port: u16,
    bypass: &[String],
) -> Result<(), EnableError> {
    holder.with_gate(None, |_| {
        enable_locked(holder, snapshot_path, host, port, bypass)
    })
}

/// Gate must be held by the caller.
fn enable_locked(
    holder: &AdapterHolder,
    snapshot_path: &Path,
    host: &str,
    port: u16,
    bypass: &[String],
) -> Result<(), EnableError> {
    if holder.is_shutting_down() {
        return Err(EnableError::Cancelled);
    }
    let adapter = holder.current();
    // Recorded before the call: a partially applied enable is still ours to undo.
    holder.set_owned_endpoint(Some((host.to_owned(), port)));
    adapter
        .enable(host, port, bypass)
        .map_err(EnableError::Os)?;
    if holder.is_shutting_down() {
        // The exit guard may have given up waiting on the gate; it restored but
        // kept the snapshot, so this late enable is undone from it (and forgets it).
        holder.set_owned_endpoint(Some((host.to_owned(), port)));
        if let Err(error) = restore_locked(holder, adapter.as_ref(), snapshot_path, port, true) {
            tracing::error!(error = %error, "restore after late enable failed");
        }
        return Err(EnableError::Cancelled);
    }
    Ok(())
}

/// The single restore operation (disable, shutdown, give-up, startup reconcile).
/// Restores only what Fracture changed; see [`restore_locked`].
pub async fn adapter_restore(
    holder: SharedAdapter,
    snapshot_path: PathBuf,
    local_port: u16,
) -> Result<(), OsProxyError> {
    tokio::task::spawn_blocking(move || restore_blocking(&holder, &snapshot_path, local_port, None))
        .await
        .unwrap_or_else(|_| Err(worker_failed("restore")))
}

/// Gated restore. `wait` bounds the gate wait (exit guard); `None` blocks.
/// When the bounded wait expired (gate not held) the snapshot is restored but
/// kept, so an enable still in flight can be undone exactly afterwards.
pub fn restore_blocking(
    holder: &AdapterHolder,
    snapshot_path: &Path,
    local_port: u16,
    wait: Option<Duration>,
) -> Result<(), OsProxyError> {
    holder.with_gate(wait, |gate_held| {
        let adapter = holder.current();
        restore_locked(
            holder,
            adapter.as_ref(),
            snapshot_path,
            local_port,
            gate_held,
        )
    })
}

/// Startup cleanup without a snapshot: turns off managed services still pointing
/// at `127.0.0.1:<local_port>`. Returns whether anything was cleared.
pub fn clear_orphan_blocking(
    holder: &AdapterHolder,
    local_port: u16,
) -> Result<bool, OsProxyError> {
    holder.with_gate(None, |_| {
        holder
            .current()
            .clear_loopback_orphan(proxy_core::consts::net::LOOPBACK_HOST, local_port)
    })
}

/// The managed-service set changed while connected: under ONE gate hold, restore
/// and forget with the old adapter, publish the new one, and enable it again
/// (which captures a fresh baseline).
pub async fn adapter_swap(
    holder: SharedAdapter,
    snapshot_path: PathBuf,
    build: AdapterBuild,
    host: String,
    port: u16,
    bypass: Vec<String>,
) -> Result<(), SwapError> {
    tokio::task::spawn_blocking(move || {
        holder.with_gate(None, |_| {
            let old = holder.current();
            let restored = restore_locked(&holder, old.as_ref(), &snapshot_path, port, true);
            holder.publish(build());
            restored.map_err(SwapError::Restore)?;
            enable_locked(&holder, &snapshot_path, &host, port, &bypass).map_err(SwapError::Enable)
        })
    })
    .await
    .unwrap_or_else(|_| Err(SwapError::Restore(worker_failed("swap"))))
}

/// Why [`adapter_swap`] did not complete.
#[derive(Debug)]
pub enum SwapError {
    /// The old services could not be restored; the new adapter is published but not enabled.
    Restore(OsProxyError),
    Enable(EnableError),
}

fn read_snapshot(path: &Path) -> Option<ProxySnapshot> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = %error, "proxy snapshot unreadable");
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            // A corrupt snapshot can never be restored; drop it so it is not re-read forever.
            tracing::warn!(path = %path.display(), error = %error, "proxy snapshot corrupt; removing");
            if let Err(remove_error) = std::fs::remove_file(path) {
                tracing::warn!(error = %remove_error, "failed to remove corrupt proxy snapshot");
            }
            None
        }
    }
}

/// Semantics (gate must be held by the caller):
/// 1. snapshot present: restore-and-forget; success is final.
/// 2. restore failed: keep the snapshot file for the next startup, then disable
///    only layers that still point at Fracture's endpoint.
/// 3. no snapshot and nothing was enabled: clear only an orphaned
///    `127.0.0.1:<local_port>` left by a previous run (adapter-level, exact match).
/// 4. no snapshot but we enabled: disable only Fracture-owned endpoints.
///
/// `forget == false` (gate not held): restore but keep the snapshot file and
/// in-memory copy, so a late enable can still be undone to the user's values.
fn restore_locked(
    holder: &AdapterHolder,
    adapter: &dyn SystemProxyAdapter,
    snapshot_path: &Path,
    local_port: u16,
    forget: bool,
) -> Result<(), OsProxyError> {
    let owned = holder.owned_endpoint();
    let Some(snapshot) = read_snapshot(snapshot_path) else {
        if let Some((host, port)) = owned {
            adapter.disable_owned(&host, port)?;
            holder.set_owned_endpoint(None);
        } else {
            adapter.clear_loopback_orphan(proxy_core::consts::net::LOOPBACK_HOST, local_port)?;
        }
        return Ok(());
    };

    let restored = if forget {
        adapter.restore_and_forget(&snapshot)
    } else {
        adapter.restore(&snapshot)
    };
    match restored {
        Ok(()) => {}
        Err(OsProxyError::SnapshotForgetFailed(detail)) => {
            tracing::error!(
                path = %snapshot_path.display(),
                detail,
                "proxy restored but snapshot could not be forgotten"
            );
        }
        Err(restore_error) => {
            tracing::warn!(error = %restore_error, "proxy restore failed; snapshot kept");
            let Some((host, port)) = owned else {
                return Err(restore_error);
            };
            adapter.disable_owned(&host, port).map_err(|fallback| {
                OsProxyError::RestoreFailed(format!("{restore_error}; fallback: {fallback}"))
            })?;
            holder.set_owned_endpoint(None);
            return Ok(());
        }
    }

    holder.set_owned_endpoint(None);
    if !forget {
        return Ok(());
    }
    // Adapters without their own bookkeeping leave the file behind; best effort.
    match std::fs::remove_file(snapshot_path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::error!(
            path = %snapshot_path.display(),
            error = %error,
            "proxy restored but snapshot file could not be removed"
        ),
    }
    Ok(())
}

/// Startup attempts after which a snapshot that never restores is given up on.
pub const MAX_STARTUP_RESTORE_ATTEMPTS: u32 = 3;

fn attempts_path(snapshot_path: &Path) -> PathBuf {
    let mut name = snapshot_path.as_os_str().to_owned();
    name.push(".attempts");
    PathBuf::from(name)
}

/// Records one failed startup restore. At [`MAX_STARTUP_RESTORE_ATTEMPTS`]
/// consecutive failures the snapshot is renamed to `*.failed` so it is never
/// retried; returns true when it was quarantined.
pub fn note_startup_restore_failure(snapshot_path: &Path) -> bool {
    let counter = attempts_path(snapshot_path);
    let attempts = std::fs::read_to_string(&counter)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    if attempts < MAX_STARTUP_RESTORE_ATTEMPTS {
        if let Err(error) = std::fs::write(&counter, attempts.to_string()) {
            tracing::warn!(path = %counter.display(), error = %error, "restore attempt counter not saved");
        }
        return false;
    }
    let mut quarantined = snapshot_path.as_os_str().to_owned();
    quarantined.push(".failed");
    let quarantined = PathBuf::from(quarantined);
    tracing::error!(
        path = %snapshot_path.display(),
        quarantined = %quarantined.display(),
        attempts,
        "proxy snapshot unrecoverable; quarantining and not retrying"
    );
    if let Err(error) = std::fs::rename(snapshot_path, &quarantined) {
        tracing::error!(error = %error, "failed to quarantine proxy snapshot");
        return false;
    }
    clear_startup_restore_attempts(snapshot_path);
    true
}

pub fn clear_startup_restore_attempts(snapshot_path: &Path) {
    match std::fs::remove_file(attempts_path(snapshot_path)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(error = %error, "restore attempt counter not cleared"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::RuleKind;
    use uuid::Uuid;

    #[test]
    fn enabled_bypass_filters_disabled() {
        let bypass = vec![
            BypassEntry {
                id: Uuid::new_v4(),
                enabled: true,
                comment: None,
                value: "localhost".into(),
                kind: RuleKind::Domain,
            },
            BypassEntry {
                id: Uuid::new_v4(),
                enabled: false,
                comment: None,
                value: "example.com".into(),
                kind: RuleKind::Domain,
            },
        ];
        assert_eq!(
            enabled_bypass_values(&bypass),
            vec!["localhost".to_string()]
        );
    }
}
