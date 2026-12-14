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

    /// Persisted baseline snapshot state loaded by this adapter, distinguishing
    /// genuine absence from an unreadable/corrupt snapshot file.
    fn saved_snapshot_state(&self) -> Result<SavedSnapshotState, OsProxyError> {
        Ok(SavedSnapshotState::Absent)
    }
}

/// Persisted baseline snapshot state observed by an adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedSnapshotState {
    Absent,
    Loaded(Box<ProxySnapshot>),
    Unreadable(String),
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

fn canonical_loopback_host(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "127.0.0.1" => Some("127.0.0.1"),
        "localhost" => Some("localhost"),
        "::1" | "[::1]" => Some("::1"),
        _ => None,
    }
}

fn is_loopback_host(value: &str) -> bool {
    canonical_loopback_host(value).is_some()
}

fn hosts_equivalent(candidate: &str, host: &str) -> bool {
    candidate.trim().eq_ignore_ascii_case(host.trim())
        || (is_loopback_host(candidate) && is_loopback_host(host))
}

/// Strict loopback host+port match for offline restore: IPv4 (`127.0.0.1`), `localhost`,
/// and IPv6 (`::1`/`[::1]`) are NOT treated as interchangeable because separate local
/// listeners may bind IPv4 vs IPv6 on the same port.
fn endpoint_matches_strict_loopback(
    endpoint: &ProxyEndpointStatus,
    expected_canonical_host: &str,
    expected_port: u16,
) -> bool {
    endpoint.enabled
        && endpoint.port == Some(expected_port)
        && endpoint.host.as_deref().and_then(canonical_loopback_host)
            == Some(expected_canonical_host)
}

pub(crate) fn layer_matches_strict_loopback(
    layer: &ProxyLayerStatus,
    expected_host: &str,
    expected_port: u16,
) -> bool {
    let Some(expected_canonical_host) = canonical_loopback_host(expected_host) else {
        return false;
    };
    let endpoints = [&layer.http, &layer.https, &layer.socks];
    layer.enabled
        && endpoints.iter().any(|endpoint| endpoint.enabled)
        && endpoints.iter().all(|endpoint| {
            !endpoint.enabled
                || endpoint_matches_strict_loopback(
                    endpoint,
                    expected_canonical_host,
                    expected_port,
                )
        })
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
    RestoreSnapshot,
    ClearOwnedDefault,
}

fn verified_endpoint(
    endpoint: &crate::model::snapshot::ProxyEndpointSnapshot,
) -> Option<(&'static str, u16)> {
    if !endpoint.enabled {
        return None;
    }
    let host = canonical_loopback_host(endpoint.host.as_deref()?)?;
    Some((host, endpoint.port?))
}

struct VerifiedSnapshotEndpoints {
    committed: Option<(&'static str, u16)>,
    pending: Option<(&'static str, u16)>,
}

fn verified_snapshot_endpoints(
    snapshot: &ProxySnapshot,
    default_host: &str,
    default_port: u16,
) -> Option<VerifiedSnapshotEndpoints> {
    let wininet = snapshot.wininet.as_ref()?;
    let committed = match wininet.applied_endpoint.as_ref() {
        Some(applied) => Some(verified_endpoint(applied)?),
        None if wininet.pending_endpoint.is_none() => {
            Some((canonical_loopback_host(default_host)?, default_port))
        }
        None => None,
    };
    let pending = match wininet.pending_endpoint.as_ref() {
        Some(pending) => Some(verified_endpoint(pending)?),
        None => None,
    };
    if committed.is_none() && pending.is_none() {
        return None;
    }
    Some(VerifiedSnapshotEndpoints { committed, pending })
}

/// Decides how offline Windows HKCU cleanup may touch `layer` without overwriting
/// foreign proxies or unrelated loopback proxies (different port or IPv4 vs IPv6).
/// An unreadable snapshot file NEVER authorizes blind reset or default clearing.
pub fn plan_offline_user_proxy_cleanup(
    layer: &ProxyLayerStatus,
    state: &SavedSnapshotState,
    default_host: &str,
    default_port: u16,
) -> OfflineProxyCleanupPlan {
    match state {
        SavedSnapshotState::Unreadable(_) => OfflineProxyCleanupPlan::LeaveUntouched,
        SavedSnapshotState::Loaded(snapshot) => {
            let Some(endpoints) = verified_snapshot_endpoints(snapshot, default_host, default_port)
            else {
                return OfflineProxyCleanupPlan::LeaveUntouched;
            };
            let matches_committed = endpoints
                .committed
                .is_some_and(|(h, p)| layer_matches_strict_loopback(layer, h, p));
            let matches_pending = endpoints
                .pending
                .is_some_and(|(h, p)| layer_matches_strict_loopback(layer, h, p));
            if matches_committed || matches_pending {
                OfflineProxyCleanupPlan::RestoreSnapshot
            } else {
                OfflineProxyCleanupPlan::LeaveUntouched
            }
        }
        SavedSnapshotState::Absent => match canonical_loopback_host(default_host) {
            Some(host) if layer_matches_strict_loopback(layer, host, default_port) => {
                OfflineProxyCleanupPlan::ClearOwnedDefault
            }
            _ => OfflineProxyCleanupPlan::LeaveUntouched,
        },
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

    fn loaded_wininet_snapshot(
        applied: Option<ProxyEndpointSnapshot>,
        pending: Option<ProxyEndpointSnapshot>,
    ) -> SavedSnapshotState {
        let mut snapshot = ProxySnapshot::empty();
        snapshot.wininet = Some(WinInetSnapshot {
            proxy_enable: 0,
            proxy_server: String::new(),
            proxy_override: String::new(),
            applied_endpoint: applied,
            pending_endpoint: pending,
        });
        SavedSnapshotState::Loaded(Box::new(snapshot))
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
        let state = loaded_wininet_snapshot(
            Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some("127.0.0.1".into()),
                port: Some(18080),
            }),
            None,
        );
        let layer = uniform_layer("127.0.0.1", 18080);

        let plan = plan_offline_user_proxy_cleanup(&layer, &state, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    }

    #[test]
    fn offline_cleanup_restores_when_pending_endpoint_matches_after_crash_before_commit() {
        let state = loaded_wininet_snapshot(
            Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some("127.0.0.1".into()),
                port: Some(TEST_PORT),
            }),
            Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some("127.0.0.1".into()),
                port: Some(18080),
            }),
        );
        let live_b = uniform_layer("127.0.0.1", 18080);

        let plan = plan_offline_user_proxy_cleanup(&live_b, &state, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    }

    #[test]
    fn offline_cleanup_leaves_untouched_when_snapshot_file_is_unreadable() {
        let owned_default = uniform_layer("127.0.0.1", TEST_PORT);
        let unreadable = SavedSnapshotState::Unreadable("invalid json".into());

        let plan =
            plan_offline_user_proxy_cleanup(&owned_default, &unreadable, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_rejects_same_port_different_loopback_family() {
        let state = loaded_wininet_snapshot(
            Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some("127.0.0.1".into()),
                port: Some(18080),
            }),
            None,
        );
        let ipv6_layer = uniform_layer("[::1]", 18080);

        let plan = plan_offline_user_proxy_cleanup(&ipv6_layer, &state, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_rejects_non_loopback_applied_host_metadata() {
        let state = loaded_wininet_snapshot(
            Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some("10.0.0.5".into()),
                port: Some(18080),
            }),
            None,
        );
        let corporate_layer = uniform_layer("10.0.0.5", 18080);

        let plan =
            plan_offline_user_proxy_cleanup(&corporate_layer, &state, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_rejects_disabled_applied_endpoint_metadata() {
        let state = loaded_wininet_snapshot(
            Some(ProxyEndpointSnapshot {
                enabled: false,
                host: Some("127.0.0.1".into()),
                port: Some(TEST_PORT),
            }),
            None,
        );
        let layer = uniform_layer("127.0.0.1", TEST_PORT);

        let plan = plan_offline_user_proxy_cleanup(&layer, &state, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_ignores_unrelated_loopback_port_even_when_snapshot_exists() {
        let state = loaded_wininet_snapshot(
            Some(ProxyEndpointSnapshot {
                enabled: true,
                host: Some("127.0.0.1".into()),
                port: Some(TEST_PORT),
            }),
            None,
        );
        let unrelated_loopback = uniform_layer("127.0.0.1", 7890);

        let plan =
            plan_offline_user_proxy_cleanup(&unrelated_loopback, &state, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::LeaveUntouched);
    }

    #[test]
    fn offline_cleanup_clears_owned_default_when_snapshot_is_absent() {
        let owned = uniform_layer("127.0.0.1", TEST_PORT);

        let plan = plan_offline_user_proxy_cleanup(
            &owned,
            &SavedSnapshotState::Absent,
            "127.0.0.1",
            TEST_PORT,
        );

        assert_eq!(plan, OfflineProxyCleanupPlan::ClearOwnedDefault);
    }

    #[test]
    fn offline_cleanup_restores_legacy_snapshot_when_default_endpoint_matches() {
        let legacy = loaded_wininet_snapshot(None, None);
        let owned_default = uniform_layer("127.0.0.1", TEST_PORT);

        let plan = plan_offline_user_proxy_cleanup(&owned_default, &legacy, "127.0.0.1", TEST_PORT);

        assert_eq!(plan, OfflineProxyCleanupPlan::RestoreSnapshot);
    }
}
