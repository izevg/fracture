//! Application configuration persisted by the service.

use serde::{Deserialize, Serialize};

use crate::config::mobile::AndroidRuntimeConfig;
use crate::{BypassEntry, SubscriptionMetadata, SubscriptionSource, WhitelistEntry};

/// Default local mixed inbound port.
pub fn default_local_port() -> u16 {
    crate::consts::net::DEFAULT_MIXED_PORT
}

fn default_managed_network_services() -> Vec<String> {
    vec!["Wi-Fi".to_string()]
}

fn default_tunnel_dns_servers() -> Vec<String> {
    vec!["1.1.1.1".to_string(), "8.8.8.8".to_string()]
}

fn default_tunnel_mtu() -> u16 {
    1500
}

/// How the service should attach the device to the proxy engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ConnectionMode {
    #[default]
    Proxy,
    Tunnel,
}

/// Persisted desktop tunnel preferences (unused until BE-10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TunnelSettings {
    #[serde(default = "default_tunnel_mtu")]
    pub mtu: u16,
    #[serde(default)]
    pub ipv6: bool,
    #[serde(default = "default_tunnel_dns_servers")]
    pub dns_servers: Vec<String>,
    /// macOS must be `utunN`; `None` means auto.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interface_name: Option<String>,
    /// Extra destinations that stay on the physical interface.
    #[serde(default)]
    pub bypass_cidrs: Vec<String>,
}

impl Default for TunnelSettings {
    fn default() -> Self {
        Self {
            mtu: default_tunnel_mtu(),
            ipv6: false,
            dns_servers: default_tunnel_dns_servers(),
            interface_name: None,
            bypass_cidrs: Vec::new(),
        }
    }
}

/// Client onboarding wizard persistence stored in service `AppConfig`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct OnboardingPersistence {
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dismissed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wizard_step: Option<String>,
}

/// Full application configuration stored on disk by the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AppConfig {
    #[serde(default = "default_local_port")]
    pub local_port: u16,
    #[serde(default)]
    pub subscription_source: Option<SubscriptionSource>,
    #[serde(default)]
    pub subscription_metadata: SubscriptionMetadata,
    #[serde(default = "default_managed_network_services")]
    pub managed_network_services: Vec<String>,
    #[serde(default)]
    pub manage_winhttp: bool,
    #[serde(default)]
    pub whitelist: Vec<WhitelistEntry>,
    #[serde(default)]
    pub bypass: Vec<BypassEntry>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xray_config_path: Option<String>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_url_path: Option<String>,
    /// Android VPN runtime options (ignored on desktop service paths).
    #[serde(default)]
    pub android: AndroidRuntimeConfig,
    /// Client-side Xray transport tuning overlays (default `off`).
    #[serde(default)]
    pub transport_tuning: crate::xray::tuning::TransportTuningConfig,
    /// User-selected profile tag for routing proxied traffic.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_profile_tag: Option<String>,
    /// First-run onboarding wizard persistence.
    #[serde(default)]
    pub onboarding: OnboardingPersistence,
    /// Desktop connection mode. Missing on v1 configs → `proxy`.
    #[serde(default)]
    pub connection_mode: ConnectionMode,
    /// Tunnel adapter settings. Missing on v1 configs → defaults.
    #[serde(default)]
    pub tunnel: TunnelSettings,
}

impl AppConfig {
    /// Single source of truth for "no subscription installed": drops the source and every
    /// piece of state derived from it (selected profile, tuning, metadata).
    pub fn clear_subscription(&mut self) {
        self.subscription_source = None;
        self.selected_profile_tag = None;
        self.transport_tuning = crate::xray::tuning::TransportTuningConfig::default();
        self.subscription_metadata = SubscriptionMetadata::default();
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            local_port: default_local_port(),
            subscription_source: None,
            subscription_metadata: SubscriptionMetadata::default(),
            managed_network_services: default_managed_network_services(),
            manage_winhttp: false,
            whitelist: Vec::new(),
            bypass: Vec::new(),
            xray_config_path: None,
            subscription_url_path: None,
            android: AndroidRuntimeConfig::default(),
            transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
            selected_profile_tag: None,
            onboarding: OnboardingPersistence::default(),
            connection_mode: ConnectionMode::Proxy,
            tunnel: TunnelSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_config_empty_json_defaults_selected_profile_tag_to_none() {
        let config: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(config.selected_profile_tag.is_none());
    }

    #[test]
    fn app_config_empty_json_defaults_onboarding_to_empty() {
        let config: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(config.onboarding, OnboardingPersistence::default());
        assert!(config.onboarding.completed_at.is_none());
        assert!(config.onboarding.dismissed_at.is_none());
        assert!(config.onboarding.wizard_step.is_none());
    }

    #[test]
    fn v1_config_json_defaults_connection_mode_and_tunnel() {
        let config: AppConfig = serde_json::from_str(&format!(
            r#"{{"local_port":{}}}"#,
            crate::consts::net::DEFAULT_MIXED_PORT
        ))
        .unwrap();
        assert_eq!(config.connection_mode, ConnectionMode::Proxy);
        assert_eq!(config.tunnel, TunnelSettings::default());
        assert_eq!(config.tunnel.mtu, 1500);
        assert_eq!(config.tunnel.dns_servers, ["1.1.1.1", "8.8.8.8"]);
        assert!(!config.tunnel.ipv6);
        assert!(config.tunnel.interface_name.is_none());
        assert!(config.tunnel.bypass_cidrs.is_empty());
    }

    #[test]
    fn connection_mode_and_tunnel_settings_roundtrip() {
        let config = AppConfig {
            connection_mode: ConnectionMode::Tunnel,
            tunnel: TunnelSettings {
                mtu: 1280,
                ipv6: true,
                dns_servers: vec!["9.9.9.9".to_string()],
                interface_name: Some("utun8".to_string()),
                bypass_cidrs: vec!["10.0.0.0/8".to_string()],
            },
            ..Default::default()
        };
        let json = serde_json::to_string(&config).expect("serialize");
        let restored: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored, config);
    }

    #[test]
    fn onboarding_persistence_serde_roundtrip() {
        let onboarding = OnboardingPersistence {
            completed_at: Some(chrono::Utc::now()),
            dismissed_at: None,
            wizard_step: Some("subscription".to_string()),
        };
        let json = serde_json::to_string(&onboarding).expect("serialize onboarding");
        let restored: OnboardingPersistence =
            serde_json::from_str(&json).expect("deserialize onboarding");
        assert_eq!(restored, onboarding);
    }
}
