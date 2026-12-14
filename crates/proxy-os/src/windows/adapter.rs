use crate::error::OsProxyError;
use crate::model::adapter::{
    layer_is_owned, ProxyEndpointStatus, ProxyStatusReport, SavedSnapshotState, SystemProxyAdapter,
};
use crate::model::snapshot::{ProxySnapshot, WinInetSnapshot};

use super::inet::winhttp;
use super::inet::wininet;
use super::{WinInetRollbackContext, WindowsProxyAdapter};

impl SystemProxyAdapter for WindowsProxyAdapter {
    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        let rollback = self.stage_pending_endpoint(host, port)?;
        if self.manage_user_proxy {
            let apply_result = self
                .wininet
                .enable(host, port, bypass)
                .and_then(|()| self.commit_applied_endpoint(host, port));
            if let Err(apply_error) = apply_result {
                if let Some(ctx) = rollback {
                    return Err(self.compensate_failed_wininet_enable(
                        host,
                        port,
                        bypass,
                        ctx,
                        apply_error,
                    ));
                }
                return Err(apply_error);
            }
        }

        if self.manage_winhttp {
            winhttp::set_proxy(self.runner.as_ref(), host, port, bypass)?;
        }

        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        if let Some(snapshot) = self.saved_snapshot()? {
            self.restore_layers(&snapshot)?;
            self.clear_saved_snapshot()
        } else {
            self.reset_layers_best_effort()
        }
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        let user_proxy = if self.manage_user_proxy {
            Some(wininet::layer_status_from_snapshot(&self.wininet.read()?))
        } else {
            None
        };
        let winhttp_proxy = if self.manage_winhttp {
            let snapshot = winhttp::show_proxy(self.runner.as_ref())?;
            Some(winhttp::layer_status_from_snapshot(&snapshot))
        } else {
            None
        };

        let user_enabled = user_proxy.as_ref().is_some_and(|layer| layer.enabled);
        let winhttp_enabled = winhttp_proxy.as_ref().is_some_and(|layer| layer.enabled);
        let enabled = user_enabled || (self.manage_winhttp && winhttp_enabled);

        let (http, https, socks) =
            if let Some(layer) = user_proxy.as_ref().filter(|layer| layer.enabled) {
                (layer.http.clone(), layer.https.clone(), layer.socks.clone())
            } else if let Some(layer) = winhttp_proxy.as_ref().filter(|layer| layer.enabled) {
                (layer.http.clone(), layer.https.clone(), layer.socks.clone())
            } else {
                (
                    ProxyEndpointStatus::disabled(),
                    ProxyEndpointStatus::disabled(),
                    ProxyEndpointStatus::disabled(),
                )
            };

        Ok(ProxyStatusReport {
            enabled,
            http,
            https,
            socks,
            managed_services: self
                .managed_services
                .iter()
                .map(|name| crate::model::adapter::ManagedServiceStatus {
                    name: name.clone(),
                    http: ProxyEndpointStatus::disabled(),
                    https: ProxyEndpointStatus::disabled(),
                    socks: ProxyEndpointStatus::disabled(),
                })
                .collect(),
            user_proxy,
            winhttp_proxy,
        })
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        self.capture_snapshot()
    }

    fn clear_loopback_orphan(&self, host: &str, port: u16) -> Result<bool, OsProxyError> {
        self.clear_owned(host, port)
    }

    fn disable_owned(&self, host: &str, port: u16) -> Result<(), OsProxyError> {
        let _ = self.clear_owned(host, port)?;
        Ok(())
    }

    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore_layers(snapshot)
    }

    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore_layers(snapshot)?;
        self.clear_saved_snapshot()
    }

    fn saved_snapshot_state(&self) -> Result<SavedSnapshotState, OsProxyError> {
        self.saved_snapshot_state_inner()
    }
}

impl WindowsProxyAdapter {
    fn clear_owned(&self, host: &str, port: u16) -> Result<bool, OsProxyError> {
        let mut errors = Vec::new();
        let mut cleared = false;

        if self.manage_user_proxy {
            match self.clear_owned_wininet(host, port) {
                Ok(did_clear) => cleared |= did_clear,
                Err(error) => errors.push(error),
            }
        }

        if self.manage_winhttp {
            match self.clear_owned_winhttp(host, port) {
                Ok(did_clear) => cleared |= did_clear,
                Err(error) => errors.push(error),
            }
        }

        if errors.is_empty() {
            Ok(cleared)
        } else {
            Err(OsProxyError::OperationFailed(errors.join("; ")))
        }
    }

    fn clear_owned_wininet(&self, host: &str, port: u16) -> Result<bool, String> {
        let snapshot = self
            .wininet
            .read()
            .map_err(|error| format!("wininet read: {error}"))?;
        let layer = wininet::layer_status_from_snapshot(&snapshot);
        if !layer_is_owned(&layer, host, port) {
            return Ok(false);
        }
        self.wininet
            .disable()
            .map_err(|error| format!("wininet: {error}"))?;
        Ok(true)
    }

    fn clear_owned_winhttp(&self, host: &str, port: u16) -> Result<bool, String> {
        let snapshot = winhttp::show_proxy(self.runner.as_ref())
            .map_err(|error| format!("winhttp read: {error}"))?;
        let layer = winhttp::layer_status_from_snapshot(&snapshot);
        if !layer_is_owned(&layer, host, port) {
            return Ok(false);
        }
        winhttp::reset_proxy(self.runner.as_ref()).map_err(|error| format!("winhttp: {error}"))?;
        Ok(true)
    }

    fn compensate_failed_wininet_enable(
        &self,
        host: &str,
        port: u16,
        bypass: &[String],
        ctx: WinInetRollbackContext,
        apply_error: OsProxyError,
    ) -> OsProxyError {
        let live = match self.wininet.read() {
            Ok(live) => live,
            Err(read_error) => {
                return OsProxyError::OperationFailed(format!(
                    "{apply_error}; rollback skipped because live proxy state could not be verified: {read_error}"
                ));
            }
        };

        if !wininet_registry_eq(&live, &ctx.pre_attempt) {
            if !live_matches_attempt_write(&live, &ctx.pre_attempt, host, port, bypass) {
                return OsProxyError::OperationFailed(format!(
                    "{apply_error}; rollback skipped because live proxy state no longer matches the attempted write"
                ));
            }
            if let Err(rollback_error) = self.wininet.restore(&ctx.pre_attempt) {
                return OsProxyError::OperationFailed(format!(
                    "{apply_error}; rollback of partial proxy state also failed: {rollback_error}"
                ));
            }
        }

        if let Err(snapshot_error) = self.revert_staged_snapshot(ctx.prior_snapshot) {
            return OsProxyError::OperationFailed(format!(
                "{apply_error}; proxy settings were restored but snapshot rollback failed: {snapshot_error}"
            ));
        }

        apply_error
    }

    fn restore_layers(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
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
                if let Err(error) = winhttp::restore(self.runner.as_ref(), winhttp_snapshot) {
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

    fn reset_layers_best_effort(&self) -> Result<(), OsProxyError> {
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
            if let Err(error) = winhttp::reset_proxy(self.runner.as_ref()) {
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

fn wininet_registry_eq(a: &WinInetSnapshot, b: &WinInetSnapshot) -> bool {
    a.proxy_enable == b.proxy_enable
        && a.proxy_server == b.proxy_server
        && a.proxy_override == b.proxy_override
}

fn live_matches_attempt_write(
    live: &WinInetSnapshot,
    pre_attempt: &WinInetSnapshot,
    host: &str,
    port: u16,
    bypass: &[String],
) -> bool {
    let expected_server = format!("{host}:{port}");
    let expected_override = wininet::format_bypass(bypass);
    live.proxy_server == expected_server
        && (live.proxy_enable == 1 || live.proxy_enable == pre_attempt.proxy_enable)
        && (live.proxy_override == expected_override
            || live.proxy_override == pre_attempt.proxy_override)
}
