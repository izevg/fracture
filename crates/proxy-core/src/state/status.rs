//! Runtime status models for service, Xray engine, and OS proxy layers.

use serde::{Deserialize, Serialize};

use crate::config::model::ConnectionMode;
use crate::error::IpcErrorKind;
use crate::protocol::subscription::SubscriptionMetadata;
use crate::state::service_state::ServiceState;

/// Why tunnel DNS is not applied while the tunnel is otherwise connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum TunnelDnsDegraded {
    /// The tunnel plan carries no DNS servers.
    NoDnsServers,
    /// No managed network service could take the tunnel DNS.
    NoManagedService,
}

/// Live tunnel adapter status (absent until a tunnel is applied).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TunnelStatus {
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default)]
    pub routes_applied: bool,
    #[serde(default)]
    pub dns_overridden: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub physical_interface: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Set when connected but system DNS is left unchanged (typed, never parsed from text).
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_degraded: Option<TunnelDnsDegraded>,
}

/// Build identity of a Fracture binary (service or tray app). Compared as typed fields,
/// never parsed from version text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BuildInfo {
    pub version: String,
    pub git_sha: String,
}

impl BuildInfo {
    #[must_use]
    pub fn new(version: &str, git_sha: &str) -> Self {
        Self {
            version: version.to_owned(),
            git_sha: git_sha.to_owned(),
        }
    }

    /// The `--version` line, e.g. `fracture-service 1.0.6 (abc1234)`; the single format.
    #[must_use]
    pub fn version_line(&self, binary: &str) -> String {
        format!("{binary} {} ({})", self.version, self.git_sha)
    }
}

/// [`BuildInfo`] of the calling crate. The caller's `build.rs` must emit
/// `FRACTURE_GIT_SHA` (see `build/cargo/git_sha.rs`).
#[macro_export]
macro_rules! build_info {
    () => {
        $crate::BuildInfo::new(env!("CARGO_PKG_VERSION"), env!("FRACTURE_GIT_SHA"))
    };
}

/// Health and lifecycle state of the Fracture service process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ServiceStatus {
    pub state: ServiceState,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Typed class of `last_error` when it came from a typed `ProxyError`; the UI
    /// matches on this, never on the message text.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub last_error_kind: Option<IpcErrorKind>,
    pub subscription: SubscriptionMetadata,
    /// Build of the running service; `None` from services that predate this field.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub build: Option<BuildInfo>,
}

impl Default for ServiceStatus {
    fn default() -> Self {
        Self {
            state: ServiceState::Stopped,
            last_error: None,
            last_error_kind: None,
            subscription: SubscriptionMetadata::default(),
            build: None,
        }
    }
}

/// State of the Xray engine process and local mixed inbound listener.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct EngineStatus {
    pub running: bool,
    pub listening: bool,
    pub port: u16,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_outbound: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray_version: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray_bin: Option<String>,
    /// Whether `xray_bin` points to an existing file (diagnostics).
    #[serde(default = "default_xray_bin_found")]
    pub xray_bin_found: bool,
    /// Candidate paths scanned when the binary was not found (no subscription secrets).
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray_searched_paths: Option<Vec<String>>,
    /// How the Xray binary path was resolved (`env_override`, `executable_relative`, etc.).
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray_bin_source: Option<String>,
}

fn default_xray_bin_found() -> bool {
    true
}

impl Default for EngineStatus {
    fn default() -> Self {
        Self {
            running: false,
            listening: false,
            port: crate::config::model::default_local_port(),
            active_outbound: None,
            last_error: None,
            xray_version: None,
            xray_bin: None,
            xray_bin_found: true,
            xray_searched_paths: None,
            xray_bin_source: None,
        }
    }
}

/// OS-level system proxy configuration state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProxyStatus {
    pub enabled: bool,
    /// macOS / WinINET user-layer proxy enabled.
    pub user_proxy_enabled: bool,
    /// Windows WinHTTP system proxy enabled (ignored on macOS).
    pub winhttp_enabled: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Combined snapshot returned by `GetStatus`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct StatusSnapshot {
    pub service: ServiceStatus,
    pub engine: EngineStatus,
    pub proxy: ProxyStatus,
    #[serde(default)]
    pub mode: ConnectionMode,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<TunnelStatus>,
    /// Monotonic per service process; `0` only on default/legacy snapshots.
    /// Clients must reset seq tracking when [`StatusSnapshot::boot_id`] changes.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seq: u64,
    /// Unix epoch milliseconds when this snapshot was produced.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub generated_at_ms: u64,
    /// Connection modes this platform can start (macOS `[proxy]`, Windows `[proxy, tunnel]`,
    /// Linux `[tunnel]`). Empty = unknown (legacy service): clients allow every mode.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<Vec<ConnectionMode>>", optional))]
    pub supported_modes: Vec<ConnectionMode>,
    /// Random per service process. Clients reset `seq` when this value changes.
    #[serde(default)]
    pub boot_id: String,
    /// Read-only connection-method status (canon.connect-carousel C8); absent on legacy snapshots.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connect_method: Option<crate::xray::connect::ConnectMethodStatus>,
}

/// Random process identity for [`StatusSnapshot::boot_id`].
#[must_use]
pub fn new_boot_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tunnel_status_roundtrip() {
        let status = TunnelStatus {
            interface: Some("utun8".to_string()),
            routes_applied: true,
            dns_overridden: false,
            physical_interface: Some("en0".to_string()),
            last_error: None,
            dns_degraded: Some(TunnelDnsDegraded::NoManagedService),
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains(r#""dns_degraded":"no_managed_service""#));
        let decoded: TunnelStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, status);
    }

    #[test]
    fn tunnel_status_legacy_json_without_dns_degraded_loads() {
        let status: TunnelStatus =
            serde_json::from_str(r#"{"interface":"utun8","routes_applied":true}"#).unwrap();
        assert_eq!(status.dns_degraded, None);
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("dns_degraded"));
    }

    #[test]
    fn service_status_build_roundtrip_and_legacy_json_loads() {
        let legacy: ServiceStatus =
            serde_json::from_str(r#"{"state":"stopped","subscription":{}}"#).unwrap();
        assert_eq!(legacy.build, None);
        assert!(!serde_json::to_string(&legacy).unwrap().contains("build"));

        let status = ServiceStatus {
            build: Some(BuildInfo::new("1.0.6", "abc1234")),
            ..ServiceStatus::default()
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains(r#""build":{"version":"1.0.6","git_sha":"abc1234"}"#));
        assert_eq!(
            serde_json::from_str::<ServiceStatus>(&json).unwrap(),
            status
        );
    }

    #[test]
    fn service_status_legacy_json_without_last_error_kind_loads() {
        let status: ServiceStatus =
            serde_json::from_str(r#"{"state":"stopped","last_error":"x","subscription":{}}"#)
                .unwrap();
        assert_eq!(status.last_error_kind, None);
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("last_error_kind"));
        let typed = ServiceStatus {
            last_error_kind: Some(IpcErrorKind::EgressUnreachable),
            ..status
        };
        let json = serde_json::to_string(&typed).unwrap();
        assert!(json.contains(r#""last_error_kind":"egress_unreachable""#));
        assert_eq!(serde_json::from_str::<ServiceStatus>(&json).unwrap(), typed);
    }

    #[test]
    fn status_snapshot_legacy_json_defaults_new_fields() {
        let snapshot: StatusSnapshot = serde_json::from_str(&format!(
            r#"{{"service":{{"state":"stopped","subscription":{{}}}},"engine":{{"running":false,"listening":false,"port":{}}},"proxy":{{"enabled":false,"user_proxy_enabled":false,"winhttp_enabled":false}}}}"#,
            crate::consts::net::DEFAULT_MIXED_PORT
        ))
        .unwrap();
        assert_eq!(snapshot.mode, ConnectionMode::Proxy);
        assert!(snapshot.tunnel.is_none());
        assert_eq!(snapshot.seq, 0);
        assert_eq!(snapshot.generated_at_ms, 0);
        assert!(snapshot.boot_id.is_empty());
    }

    #[test]
    fn legacy_snapshot_without_supported_modes_loads() {
        let mut legacy = serde_json::to_value(StatusSnapshot::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("supported_modes");
        let decoded: StatusSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(decoded.supported_modes.is_empty());
    }

    #[test]
    fn legacy_snapshot_without_connect_method_loads() {
        let legacy = serde_json::to_value(StatusSnapshot::default()).unwrap();
        assert!(legacy.get("connect_method").is_none());
        let decoded: StatusSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(decoded.connect_method, None);
    }

    #[test]
    fn snapshot_connect_method_roundtrip() {
        use crate::xray::connect::{ConnectMethodSource, ConnectMethodStatus};
        let snapshot = StatusSnapshot {
            connect_method: Some(ConnectMethodStatus {
                source: ConnectMethodSource::Overlay,
                probing: false,
                last_probe_unix: Some(7),
                error_kind: None,
            }),
            ..Default::default()
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(json.contains(r#""connect_method":{"source":"overlay""#));
        assert_eq!(
            serde_json::from_str::<StatusSnapshot>(&json).unwrap(),
            snapshot
        );
    }
}
