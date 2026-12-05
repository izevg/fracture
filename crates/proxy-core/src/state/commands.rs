//! IPC command and response DTOs for tray ↔ service communication.

use serde::{Deserialize, Serialize};

use crate::config::model::{AppConfig, ConnectionMode};
use crate::config::rules::{BypassEntry, WhitelistEntry};
use crate::error::{IpcErrorKind, ProxyError};
use crate::profile::features::SubscriptionCapabilities;
use crate::profile::progress::SubscriptionProgress;
use crate::protocol::subscription::{SubscriptionMetadata, SubscriptionSource};
use crate::relay_auth::{VkAuthStatus, VkTurnTestResult};
use crate::state::status::StatusSnapshot;
use crate::telemetry::logs::{LogEvent, LogLevel, LogSource};
use crate::telemetry::metrics::RuntimeMetricsSnapshot;
use crate::telemetry::paths::TransportPathsSnapshot;

/// Whitelisted commands the tray may send to the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
// Wire shape is the public IPC contract (serde/ts-rs); boxing SaveConfig would be churn for a short-lived value.
#[allow(clippy::large_enum_variant)]
pub enum IpcCommand {
    GetStatus,
    GetMetrics,
    GetMetricsHistory,
    GetTransportPaths {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        allow_relay_fallback: Option<bool>,
    },
    CompareTransportPaths {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        allow_relay_fallback: Option<bool>,
    },
    EnableProxy,
    DisableProxy,
    /// Preferred connect command. `None` and `Some(Proxy)` map to the enable path.
    Connect {
        mode: Option<ConnectionMode>,
        /// Permit a relay only if this attempt's direct connection fails.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        allow_relay_fallback: Option<bool>,
        /// Force a specific relay binding ID (e.g. `vk-turn-fvds1`) instead of Direct.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        preferred_binding_id: Option<String>,
    },
    /// Preferred disconnect command (alias of [`IpcCommand::DisableProxy`]).
    Disconnect,
    RestartEngine,
    InstallSubscription {
        source: SubscriptionSource,
    },
    UpdateSubscription,
    DeleteSubscription,
    GetConfig,
    SaveConfig {
        config: AppConfig,
    },
    GetRules,
    SaveRules {
        whitelist: Vec<WhitelistEntry>,
        bypass: Vec<BypassEntry>,
    },
    PreviewXrayConfig {
        /// When set, preview uses this draft tuning instead of persisted config.
        transport_tuning: Option<crate::xray::tuning::TransportTuningConfig>,
    },
    SelectProfile {
        tag: String,
    },
    TailLogs {
        #[cfg_attr(feature = "ts", ts(type = "number | null"))]
        after_id: Option<u64>,
        limit: Option<u32>,
        sources: Option<Vec<LogSource>>,
        levels: Option<Vec<LogLevel>>,
    },
    GetVkAuthStatus,
    SaveVkAuthToken {
        access_token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        user_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional, type = "number"))]
        expires_in_secs: Option<u64>,
    },
    ClearVkAuthToken,
    TestVkTurnCredentials,
}

/// Typed response envelope returned by the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "response", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum IpcResponse {
    Status {
        snapshot: StatusSnapshot,
    },
    Metrics {
        snapshot: RuntimeMetricsSnapshot,
    },
    MetricsHistory {
        latest: RuntimeMetricsSnapshot,
        samples: Vec<RuntimeMetricsSnapshot>,
    },
    TransportPaths {
        snapshot: TransportPathsSnapshot,
    },
    Config {
        config: AppConfig,
    },
    Rules {
        whitelist: Vec<WhitelistEntry>,
        bypass: Vec<BypassEntry>,
    },
    Subscription {
        metadata: SubscriptionMetadata,
    },
    Progress {
        progress: SubscriptionProgress,
    },
    XrayConfigPreview {
        #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
        config: serde_json::Value,
        capabilities: SubscriptionCapabilities,
        selected_profile_tag: Option<String>,
    },
    LogTail {
        events: Vec<LogEvent>,
        #[cfg_attr(feature = "ts", ts(type = "number | null"))]
        next_cursor: Option<u64>,
    },
    VkAuthStatus {
        status: VkAuthStatus,
    },
    VkTurnTest {
        result: VkTurnTestResult,
    },
    Ok,
    Error {
        #[serde(default)]
        kind: IpcErrorKind,
        #[serde(default)]
        message: String,
        #[serde(default)]
        error: ProxyError,
    },
}

impl IpcResponse {
    /// Wraps a successful empty acknowledgement.
    pub fn ok() -> Self {
        Self::Ok
    }

    /// Wraps a structured error.
    pub fn err(error: ProxyError) -> Self {
        Self::Error {
            kind: error.kind,
            message: error.user_message.clone(),
            error,
        }
    }

    /// Wraps a typed IPC error without a pre-built [`ProxyError`].
    pub fn err_kind(kind: IpcErrorKind, message: impl Into<String>) -> Self {
        let message = message.into();
        Self::Error {
            kind,
            message: message.clone(),
            error: ProxyError::with_kind(kind, kind.as_code(), message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::model::AppConfig;
    use crate::profile::progress::{SubscriptionProgress, SubscriptionProgressPhase};
    use crate::telemetry::logs::{LogEvent, LogLevel, LogSource};
    use crate::telemetry::metrics::{MetricsSource, RuntimeMetricsSnapshot};

    #[test]
    fn subscription_progress_roundtrip_json() {
        let progress = SubscriptionProgress {
            phase: SubscriptionProgressPhase::Downloading,
            message: Some("Fetching subscription".to_string()),
        };
        let json = serde_json::to_string(&progress).unwrap();
        let decoded: SubscriptionProgress = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, progress);
    }

    #[test]
    fn ipc_response_progress_roundtrip_json() {
        let response = IpcResponse::Progress {
            progress: SubscriptionProgress {
                phase: SubscriptionProgressPhase::Validating,
                message: None,
            },
        };
        let json = serde_json::to_string(&response).unwrap();
        let decoded: IpcResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn ipc_metrics_response_roundtrip_json() {
        let response = IpcResponse::Metrics {
            snapshot: RuntimeMetricsSnapshot {
                ping_ms: Some(25),
                ping_sampled_at: Some(1_700_000_000_000),
                rx_bytes_total: 10_000,
                tx_bytes_total: 5_000,
                rx_bps: Some(2_000),
                tx_bps: Some(1_000),
                sampled_at: 1_700_000_000_000,
                source: MetricsSource::XrayObservatory,
                stale: false,
                connected_since: Some(1_699_999_900_000),
                session_id: Some("sess-1".to_string()),
                seq: Some(1),
            },
        };
        let json = serde_json::to_string(&response).unwrap();
        let decoded: IpcResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn ipc_command_roundtrip_json() {
        let command = IpcCommand::GetStatus;
        let json = serde_json::to_string(&command).unwrap();
        let decoded: IpcCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, command);
    }

    #[test]
    fn connect_preserves_explicit_relay_consent_and_legacy_wire_shape() {
        let legacy = serde_json::json!({"command": "connect", "mode": "proxy"});
        let opted_in = serde_json::json!({
            "command": "connect",
            "mode": "proxy",
            "allow_relay_fallback": true
        });

        let legacy_command: IpcCommand = serde_json::from_value(legacy.clone()).unwrap();
        let opted_in_command: IpcCommand = serde_json::from_value(opted_in.clone()).unwrap();

        assert_eq!(serde_json::to_value(legacy_command).unwrap(), legacy);
        assert_eq!(serde_json::to_value(opted_in_command).unwrap(), opted_in);
    }

    #[test]
    fn ipc_response_error_roundtrip_json() {
        let response = IpcResponse::err(ProxyError::new(
            IpcErrorKind::Internal,
            "service.unavailable",
            "Service is not running",
        ));
        let json = serde_json::to_string(&response).unwrap();
        let decoded: IpcResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn save_config_command_carries_config() {
        let config = AppConfig::default();
        let command = IpcCommand::SaveConfig {
            config: config.clone(),
        };
        let json = serde_json::to_string(&command).unwrap();
        let decoded: IpcCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, command);
    }

    #[test]
    fn select_profile_command_roundtrip_json() {
        let command = IpcCommand::SelectProfile {
            tag: "proxy-ws-1".to_string(),
        };
        let json = serde_json::to_string(&command).unwrap();
        let decoded: IpcCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, command);
    }

    #[test]
    fn xray_config_preview_response_roundtrip_json() {
        let response = IpcResponse::XrayConfigPreview {
            config: serde_json::json!({"log": {"loglevel": "info"}}),
            capabilities: SubscriptionCapabilities::default(),
            selected_profile_tag: Some("proxy-ws-1".to_string()),
        };
        let json = serde_json::to_string(&response).unwrap();
        let decoded: IpcResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, response);
    }

    #[test]
    fn tail_logs_command_roundtrip_json() {
        let command = IpcCommand::TailLogs {
            after_id: Some(42),
            limit: Some(100),
            sources: Some(vec![LogSource::Service, LogSource::Xray]),
            levels: Some(vec![LogLevel::Warn, LogLevel::Error]),
        };
        let json = serde_json::to_string(&command).unwrap();
        let decoded: IpcCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, command);
    }

    #[test]
    fn log_tail_response_roundtrip_json() {
        let response = IpcResponse::LogTail {
            events: vec![LogEvent {
                id: 1,
                timestamp_ms: 1_700_000_000_000,
                level: LogLevel::Info,
                source: LogSource::Service,
                message: "service ready".to_string(),
            }],
            next_cursor: Some(1),
        };
        let json = serde_json::to_string(&response).unwrap();
        let decoded: IpcResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, response);
    }
}
