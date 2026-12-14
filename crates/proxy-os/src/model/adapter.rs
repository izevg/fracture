use crate::error::OsProxyError;
use crate::model::snapshot::ProxySnapshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyEndpointStatus {
    pub enabled: bool,
    pub host: Option<String>,
    pub port: Option<u16>,
}

impl ProxyEndpointStatus {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            host: None,
            port: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyLayerStatus {
    pub enabled: bool,
    pub http: ProxyEndpointStatus,
    pub https: ProxyEndpointStatus,
    pub socks: ProxyEndpointStatus,
}

impl ProxyLayerStatus {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            http: ProxyEndpointStatus::disabled(),
            https: ProxyEndpointStatus::disabled(),
            socks: ProxyEndpointStatus::disabled(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedServiceStatus {
    pub name: String,
    pub http: ProxyEndpointStatus,
    pub https: ProxyEndpointStatus,
    pub socks: ProxyEndpointStatus,
}

/// Aggregated proxy status for the current platform adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyStatusReport {
    pub enabled: bool,
    pub http: ProxyEndpointStatus,
    pub https: ProxyEndpointStatus,
    pub socks: ProxyEndpointStatus,
    pub managed_services: Vec<ManagedServiceStatus>,
    /// Windows only: WinINET / per-user proxy layer.
    pub user_proxy: Option<ProxyLayerStatus>,
    /// Windows only: WinHTTP service proxy layer.
    pub winhttp_proxy: Option<ProxyLayerStatus>,
}

impl ProxyStatusReport {
    pub fn disabled(managed_services: &[String]) -> Self {
        Self {
            enabled: false,
            http: ProxyEndpointStatus::disabled(),
            https: ProxyEndpointStatus::disabled(),
            socks: ProxyEndpointStatus::disabled(),
            managed_services: managed_services
                .iter()
                .map(|name| ManagedServiceStatus {
                    name: name.clone(),
                    http: ProxyEndpointStatus::disabled(),
                    https: ProxyEndpointStatus::disabled(),
                    socks: ProxyEndpointStatus::disabled(),
                })
                .collect(),
            user_proxy: None,
            winhttp_proxy: None,
        }
    }
}

pub trait SystemProxyAdapter: Send + Sync {
    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError>;
    fn disable(&self) -> Result<(), OsProxyError>;
    fn status(&self) -> Result<ProxyStatusReport, OsProxyError>;
    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError>;
    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError>;

    /// Restores `snapshot` and forgets it (in memory and on disk) so the next
    /// `enable` captures a fresh baseline. All service restore paths use this.
    ///
    /// Failure kinds are distinct: a restore failure leaves the snapshot in
    /// place (retry later); [`OsProxyError::SnapshotForgetFailed`] means the OS
    /// WAS restored and only the snapshot bookkeeping could not be cleared.
    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError>;

    /// Turns off only the proxy layers/services whose current value points at
    /// `host:port` (Fracture's own endpoint) and leaves every other value alone.
    /// Used when no snapshot exists to restore from.
    fn disable_owned(&self, host: &str, port: u16) -> Result<(), OsProxyError>;

    /// Snapshot-less cleanup: turns off managed services whose proxy is exactly
    /// the loopback `host:port` Fracture would have set (a crashed run's orphan).
    /// Returns whether anything was cleared. Platforms without such an orphan
    /// mode keep the default no-op.
    fn clear_loopback_orphan(&self, _host: &str, _port: u16) -> Result<bool, OsProxyError> {
        Ok(false)
    }
}

/// True when `endpoint` is enabled and points at the loopback `host:port` Fracture owns.
pub fn endpoint_is_owned(endpoint: &ProxyEndpointStatus, host: &str, port: u16) -> bool {
    endpoint.enabled
        && endpoint.port == Some(port)
        && endpoint
            .host
            .as_deref()
            .is_some_and(|candidate| hosts_equivalent(candidate, host))
}

fn is_loopback_host(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    )
}

fn hosts_equivalent(candidate: &str, host: &str) -> bool {
    candidate.trim().eq_ignore_ascii_case(host.trim())
        || (is_loopback_host(candidate) && is_loopback_host(host))
}

/// A layer is owned only if it is enabled and EVERY enabled endpoint is ours;
/// a layer that mixes in a user endpoint is left untouched.
pub fn layer_is_owned(layer: &ProxyLayerStatus, host: &str, port: u16) -> bool {
    let endpoints = [&layer.http, &layer.https, &layer.socks];
    layer.enabled
        && endpoints.iter().any(|endpoint| endpoint.enabled)
        && endpoints
            .iter()
            .all(|endpoint| !endpoint.enabled || endpoint_is_owned(endpoint, host, port))
}

/// Action for offline Windows HKCU proxy cleanup when the Fracture service is unavailable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflineProxyCleanupPlan {
    LeaveUntouched,
    RestoreSnapshot(Box<ProxySnapshot>),
    ClearOwnedDefault,
}

fn verified_applied_endpoint<'a>(
    snapshot: &'a ProxySnapshot,
    default_host: &'a str,
    default_port: u16,
) -> Option<(&'a str, u16)> {
    let wininet = snapshot.wininet.as_ref()?;
    match wininet.applied_endpoint.as_ref() {
        Some(applied) if applied.enabled => {
            let host = applied
                .host
                .as_deref()
                .map(str::trim)
                .filter(|host| !host.is_empty())?;
            Some((host, applied.port?))
        }
        Some(_) => None,
        None => Some((default_host, default_port)),
    }
}

/// Decides how offline Windows HKCU cleanup may touch `layer` without overwriting
/// foreign proxies or unrelated loopback proxies on other ports.
pub fn plan_offline_user_proxy_cleanup(
    layer: &ProxyLayerStatus,
    snapshot_json: Option<&str>,
    default_host: &str,
    default_port: u16,
) -> OfflineProxyCleanupPlan {
    if let Some(raw) = snapshot_json {
        if let Ok(snapshot) = serde_json::from_str::<ProxySnapshot>(raw) {
            if let Some((host, port)) =
                verified_applied_endpoint(&snapshot, default_host, default_port)
            {
                return if layer_is_owned(layer, host, port) {
                    OfflineProxyCleanupPlan::RestoreSnapshot(Box::new(snapshot))
                } else {
                    OfflineProxyCleanupPlan::LeaveUntouched
                };
            }
        }
    }
    if layer_is_owned(layer, default_host, default_port) {
        OfflineProxyCleanupPlan::ClearOwnedDefault
    } else {
        OfflineProxyCleanupPlan::LeaveUntouched
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::snapshot::{ProxyEndpointSnapshot, WinInetSnapshot};
    use crate::TEST_PORT;

    fn endpoint(host: &str, port: u16) -> ProxyEndpointStatus {
        ProxyEndpointStatus {
            enabled: true,
            host: Some(host.into()),
            port: Some(port),
        }
    }

    fn uniform_layer(host: &str, port: u16) -> ProxyLayerStatus {
        let ep = endpoint(host, port);
        ProxyLayerStatus {
            enabled: true,
            http: ep.clone(),
            https: ep.clone(),
            socks: ep,
        }
    }

    fn wininet_snapshot_json(applied: Option<ProxyEndpointSnapshot>) -> String {
        let mut snapshot = ProxySnapshot::empty();
        snapshot.wininet = Some(WinInetSnapshot {
            proxy_enable: 0,
            proxy_server: String::new(),
            proxy_override: String::new(),
            applied_endpoint: applied,
        });
        serde_json::to_string(&snapshot).expect("serialize snapshot")
    }

    #[test]
    fn owned_endpoint_matches_loopback_aliases_and_port_only() {
        assert!(endpoint_is_owned(
            &endpoint("localhost", TEST_PORT),
            "127.0.0.1",
            TEST_PORT
        ));
        assert!(!endpoint_is_owned(
            &endpoint("127.0.0.1", 3128),
            "127.0.0.1",
            TEST_PORT
        ));
        assert!(!endpoint_is_owned(
            &endpoint("10.0.0.1", TEST_PORT),
            "127.0.0.1",
            TEST_PORT
        ));
        assert!(!endpoint_is_owned(
            &ProxyEndpointStatus::disabled(),
            "127.0.0.1",
            TEST_PORT
        ));
    }

    #[test]
    fn mixed_layer_is_not_owned() {
        let mut layer = ProxyLayerStatus::disabled();
        layer.enabled = true;
        layer.http = endpoint("127.0.0.1", TEST_PORT);
        assert!(layer_is_owned(&layer, "127.0.0.1", TEST_PORT));
        layer.socks = endpoint("10.0.0.1", 1080);
        assert!(!layer_is_owned(&layer, "127.0.0.1", TEST_PORT));
    }

    #[test]
    fn offline_cleanup_restores_validated_snapshot_for_matching_custom_port() {
        let raw = wininet_snapshot_json(Some(ProxyEndpointSnapshot {
            enabled: true,
            host: Some("127.0.0.1".into()),
            port: Some(18080),
        }));
        let layer = uniform_layer("127.0.0.1", 18080);

        let plan = plan_offline_user_proxy_cleanup(&layer, Some(&raw), "127.0.0.1", TEST_PORT);

        assert!(matches!(plan, OfflineProxyCleanupPlan::RestoreSnapshot(_)));
    }

    #[test]
    fn offline_cleanup_ignores_unrelated_loopback_proxy_even_when_snapshot_exists() {
        let raw = wininet_snapshot_json(Some(ProxyEndpointSnapshot {
            enabled: true,
            host: Some("127.0.0.1".into()),
            port: Some(TEST_PORT),
        }));
        let unrelated_loopback = uniform_layer("127.0.0.1", 7890);

        let plan = plan_offline_user_proxy_cleanup(
            &unrelated_loopback,
            Some(&raw),
            "127.0.0.1",
            TEST_PORT,
        );

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_ignores_foreign_proxy_with_corrupt_snapshot() {
        let unrelated_loopback = uniform_layer("127.0.0.1", 7890);

        let plan = plan_offline_user_proxy_cleanup(
            &unrelated_loopback,
            Some("{corrupt json"),
            "127.0.0.1",
            TEST_PORT,
        );

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_clears_owned_default_when_snapshot_is_missing() {
        let owned = uniform_layer("127.0.0.1", TEST_PORT);

        let plan = plan_offline_user_proxy_cleanup(&owned, None, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::ClearOwnedDefault);
    }

    #[test]
    fn offline_cleanup_restores_legacy_snapshot_only_when_default_endpoint_matches() {
        let legacy = wininet_snapshot_json(None);
        let owned_default = uniform_layer("127.0.0.1", TEST_PORT);

        let plan =
            plan_offline_user_proxy_cleanup(&owned_default, Some(&legacy), "127.0.0.1", TEST_PORT);

        assert!(matches!(plan, OfflineProxyCleanupPlan::RestoreSnapshot(_)));
    }
}
