use crate::error::OsProxyError;
use crate::model::adapter::{
    layer_is_owned, ProxyEndpointStatus, ProxyStatusReport, SavedSnapshotState, SystemProxyAdapter,
};
use crate::model::snapshot::ProxySnapshot;

use super::inet::winhttp;
use super::inet::wininet;
use super::WindowsProxyAdapter;

impl SystemProxyAdapter for WindowsProxyAdapter {
    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        self.stage_pending_endpoint(host, port)?;
        if self.manage_user_proxy {
            self.wininet.enable(host, port, bypass)?;
            self.commit_applied_endpoint(host, port)?;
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
}
