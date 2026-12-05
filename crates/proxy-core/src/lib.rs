//! Pure domain logic for Fracture: configuration, status, IPC DTOs, and rules.
//!
//! This crate intentionally has no dependencies on Tauri, OS APIs, shell commands, or UI.
//!
//! # Public API
//!
//! Domain paths are canonical (`proxy_core::xray::config::build_xray_config`,
//! `proxy_core::consts::net::MIXED_INBOUND_TAG`). The crate root re-exports only the
//! items imported through the root by at least two dependents, grouped by user:
//!
//! - **IPC contract (proxy-ipc + proxy-service + tauri):** [`IpcCommand`],
//!   [`IpcResponse`], [`SubscriptionProgress`].
//! - **Service + tauri (status, config, rules, logs, metrics, profile, xray build):**
//!   [`AppConfig`], [`ConnectionMode`], [`StatusSnapshot`] and its status parts,
//!   [`LogEvent`] family, [`RuntimeMetricsSnapshot`] and metrics helpers,
//!   [`BypassEntry`]/[`WhitelistEntry`] validators, subscription parsing/selection,
//!   [`XrayBuildInput`]/[`build_xray_config`], [`TransportTuningConfig`].
//! - **proxy-ipc + proxy-service:** [`SubscriptionProgressPhase`].

#![deny(clippy::all)]

pub mod config;
pub mod consts;
pub mod error;
#[cfg(feature = "ts")]
pub mod export;
pub mod profile;
pub mod protocol;
pub mod relay;
pub mod relay_auth;
pub mod state;
pub mod telemetry;
pub mod update;
pub mod xray;

// Curated root re-exports: only items imported through the crate root by >= 2 of
// {proxy-ipc, proxy-os, proxy-service, tauri}. Everything else is reached via its
// domain path (`proxy_core::xray::config::…`, `proxy_core::consts::net::…`).
pub use config::model::{AppConfig, ConnectionMode};
pub use config::rules::{
    validate_bypass, validate_whitelist, BypassEntry, RuleKind, WhitelistEntry,
};
pub use error::{IpcErrorKind, ProxyError};
pub use profile::features::{
    apply_runtime_capability_gates, resolve_selected_profile_tag, validate_profile_selection,
};
pub use profile::progress::{SubscriptionProgress, SubscriptionProgressPhase};
pub use protocol::subscription::{SubscriptionMetadata, SubscriptionSource};
pub use protocol::subscription_body::parse_subscription_links;
pub use relay_auth::{VkAuthStatus, VkTurnTestResult};
pub use state::commands::{IpcCommand, IpcResponse};
pub use state::service_state::ServiceState;
pub use state::status::{BuildInfo, EngineStatus, ProxyStatus, ServiceStatus, StatusSnapshot};
pub use telemetry::logs::{
    infer_log_level, redact_log_message, LogEvent, LogLevel, LogSource, LogTailResponse,
};
pub use telemetry::metrics::{compute_bps, is_stale, MetricsSource, RuntimeMetricsSnapshot};
pub use telemetry::xray_metrics::parse_xray_debug_vars;
pub use xray::config::{
    build_xray_config, metrics_listen_port, XrayBuildInput, XrayInboundProfile,
};
pub use xray::tuning::{validate_transport_tuning_full, TransportTuningConfig};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::model::{default_local_port, OnboardingPersistence, TunnelSettings};

    #[test]
    fn app_config_defaults_via_serde() {
        let config: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config.local_port, default_local_port());
        assert_eq!(config.managed_network_services, vec!["Wi-Fi".to_string()]);
        assert!(!config.manage_winhttp);
        assert!(config.whitelist.is_empty());
        assert!(config.bypass.is_empty());
        assert_eq!(config.onboarding, OnboardingPersistence::default());
        assert_eq!(config.connection_mode, ConnectionMode::Proxy);
        assert_eq!(config.tunnel, TunnelSettings::default());
    }
}
