//! Android runtime preferences plus the VPN session / state-machine contract.
//!
//! `AndroidRuntimeConfig` stays on `AppConfig` (desktop ignores it). Session and
//! VPN lifecycle types are the SA-02 oracle consumed by BE-05/BE-06/BE-08.

use serde::{Deserialize, Serialize};

/// Tun stack preference for VPNService / Xray integration (foundation; not wired to native yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum AndroidTunStack {
    /// gVisor stack (common default for Xray tun inbound).
    #[default]
    Gvisor,
    /// OS system stack when device supports it.
    System,
}

/// Android VPN runtime options stored in `AppConfig` (ignored on desktop).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AndroidRuntimeConfig {
    #[serde(default)]
    pub tun_stack: AndroidTunStack,
    /// Per-app VPN routing (future); requires Android VPNService builder APIs.
    #[serde(default)]
    pub per_app_mode: bool,
}

/// Tauri inlined plugin name for Android VpnService events.
pub const ANDROID_VPN_PLUGIN_NAME: &str = "android-vpn";
/// Default ACL permission for `android-vpn` (`registerListener`, `removeListener`).
pub const ANDROID_VPN_PERMISSION_DEFAULT: &str = "android-vpn:default";
/// Tauri inlined plugin name for Android settings / deep-link events.
pub const ANDROID_SETTINGS_PLUGIN_NAME: &str = "android-settings";
/// Default ACL permission for `android-settings` (`registerListener`, `removeListener`).
pub const ANDROID_SETTINGS_PERMISSION_DEFAULT: &str = "android-settings:default";
/// Commands exposed by both inlined Android plugins.
pub const ANDROID_INLINE_PLUGIN_COMMANDS: &[&str] = &["registerListener", "removeListener"];

/// A fixed HTTPS destination used to check the running relay session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEgressTarget {
    pub url: String,
    pub expected_status: Option<u16>,
}

/// Rust-owned deadlines for the Android post-start relay check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEgressBudget {
    pub total_ms: u32,
    pub per_target_ms: u32,
}

/// Rust-owned session handed to Kotlin `startVpn` (camelCase on the Kotlin wire).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XraySessionSpec {
    pub config_json: String,
    /// `config_json` without `tun` inbounds. libXray `TestXray` builds the full instance, and
    /// the Android tun inbound would attach to whatever fd `xray.tun.fd` holds, so the
    /// preflight validates this variant instead.
    pub preflight_config_json: String,
    pub inbound_tag: String,
    pub mtu: u16,
    pub dns_servers: Vec<String>,
    pub tun_address_v4: String,
    pub tun_address_v6: Option<String>,
    pub log_level: String,
    /// UUID v4 string identifying this VPN session.
    pub session_id: String,
    /// First proxy outbound tag in `config_json` (status display + metrics fallback).
    #[serde(default)]
    pub active_outbound: Option<String>,
    /// Targets for the post-start relay check. Direct and older sessions omit them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relay_egress_targets: Vec<RelayEgressTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_egress_budget: Option<RelayEgressBudget>,
}

/// Android VPN lifecycle state. Single writer: `FractureVpnService`.
///
/// `AndroidVpnPlugin` may write only `permission_required` / `permission_denied`
/// from the prepare flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidVpnState {
    Disconnected,
    Preparing,
    Connecting,
    Connected,
    Reconnecting,
    Disconnecting,
    PermissionDenied,
    PermissionRequired,
    Revoked,
    AnotherVpnActive,
    NoSubscription,
    XrayRuntimeMissing,
    Error,
}

impl AndroidVpnState {
    pub const ALL: [Self; 13] = [
        Self::Disconnected,
        Self::Preparing,
        Self::Connecting,
        Self::Connected,
        Self::Reconnecting,
        Self::Disconnecting,
        Self::PermissionDenied,
        Self::PermissionRequired,
        Self::Revoked,
        Self::AnotherVpnActive,
        Self::NoSubscription,
        Self::XrayRuntimeMissing,
        Self::Error,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Preparing => "preparing",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Disconnecting => "disconnecting",
            Self::PermissionDenied => "permission_denied",
            Self::PermissionRequired => "permission_required",
            Self::Revoked => "revoked",
            Self::AnotherVpnActive => "another_vpn_active",
            Self::NoSubscription => "no_subscription",
            Self::XrayRuntimeMissing => "xray_runtime_missing",
            Self::Error => "error",
        }
    }
}

/// Events applied to [`android_vpn_transition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidVpnEvent {
    PrepareRequested,
    PermissionGranted,
    PermissionDenied,
    StartRequested,
    TunnelEstablished,
    CoreReady,
    NetworkLost,
    NetworkRestored,
    ReconnectGaveUp,
    StopRequested,
    TeardownComplete,
    Revoked,
    StartFailed,
}

impl AndroidVpnEvent {
    pub const ALL: [Self; 13] = [
        Self::PrepareRequested,
        Self::PermissionGranted,
        Self::PermissionDenied,
        Self::StartRequested,
        Self::TunnelEstablished,
        Self::CoreReady,
        Self::NetworkLost,
        Self::NetworkRestored,
        Self::ReconnectGaveUp,
        Self::StopRequested,
        Self::TeardownComplete,
        Self::Revoked,
        Self::StartFailed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PrepareRequested => "prepare_requested",
            Self::PermissionGranted => "permission_granted",
            Self::PermissionDenied => "permission_denied",
            Self::StartRequested => "start_requested",
            Self::TunnelEstablished => "tunnel_established",
            Self::CoreReady => "core_ready",
            Self::NetworkLost => "network_lost",
            Self::NetworkRestored => "network_restored",
            Self::ReconnectGaveUp => "reconnect_gave_up",
            Self::StopRequested => "stop_requested",
            Self::TeardownComplete => "teardown_complete",
            Self::Revoked => "revoked",
            Self::StartFailed => "start_failed",
        }
    }
}

/// Status push payload. `seq` is monotonic per process, written only by the service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AndroidVpnStatusEvent {
    pub state: AndroidVpnState,
    pub seq: u64,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub updated_at_ms: u64,
    /// Read-only connection-method status filled by Rust (canon.connect-carousel C8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_method: Option<crate::xray::connect::ConnectMethodStatus>,
}

/// Reference oracle: next state or `None` if the event is rejected.
///
/// `start_failed` is unclassified: `connecting` → `error`, `reconnecting` stays
/// `reconnecting`, every other state → `None`. Entries into the classified
/// terminals (`no_subscription`, `another_vpn_active`, `xray_runtime_missing`)
/// are writer-owned (see `writer_entries` in the fixture), not oracle
/// transitions; a 2-tuple cannot decide them.
#[must_use]
pub fn android_vpn_transition(
    state: AndroidVpnState,
    event: AndroidVpnEvent,
) -> Option<AndroidVpnState> {
    use AndroidVpnEvent as Event;
    use AndroidVpnState as State;

    match event {
        Event::PrepareRequested => match state {
            State::Connecting | State::Connected | State::Reconnecting | State::Disconnecting => {
                None
            }
            _ => Some(State::Preparing),
        },
        Event::PermissionGranted => match state {
            State::Preparing | State::PermissionRequired => Some(State::Disconnected),
            _ => None,
        },
        Event::PermissionDenied => match state {
            State::Preparing | State::PermissionRequired | State::Disconnected => {
                Some(State::PermissionDenied)
            }
            _ => None,
        },
        Event::StartRequested => match state {
            State::Disconnected | State::Preparing | State::Error => Some(State::Connecting),
            // Kotlin REJECT_START_TEARDOWN: the plugin's desire-seq replays START after teardown.
            State::Connected | State::Connecting | State::Disconnecting => None,
            State::Reconnecting => Some(State::Connecting),
            State::Revoked | State::PermissionDenied => Some(State::PermissionRequired),
            State::PermissionRequired
            | State::AnotherVpnActive
            | State::NoSubscription
            | State::XrayRuntimeMissing => Some(State::Connecting),
        },
        Event::TunnelEstablished => match state {
            State::Connecting => Some(State::Connecting),
            State::Reconnecting => Some(State::Reconnecting),
            _ => None,
        },
        Event::CoreReady => match state {
            State::Connecting | State::Reconnecting => Some(State::Connected),
            _ => None,
        },
        Event::NetworkLost => match state {
            State::Connected | State::Connecting => Some(State::Reconnecting),
            State::Reconnecting => Some(State::Reconnecting),
            _ => None,
        },
        Event::NetworkRestored => match state {
            State::Reconnecting => Some(State::Connecting),
            _ => None,
        },
        Event::ReconnectGaveUp => match state {
            State::Reconnecting | State::Connecting => Some(State::Disconnected),
            _ => None,
        },
        Event::StopRequested => match state {
            State::Preparing | State::Connecting | State::Connected | State::Reconnecting => {
                Some(State::Disconnecting)
            }
            State::Disconnecting => Some(State::Disconnecting),
            _ => None,
        },
        Event::TeardownComplete => match state {
            State::Disconnecting
            | State::PermissionDenied
            | State::PermissionRequired
            | State::Revoked
            | State::AnotherVpnActive
            | State::NoSubscription
            | State::XrayRuntimeMissing
            | State::Error => Some(State::Disconnected),
            _ => None,
        },
        Event::Revoked => match state {
            State::Disconnected => None,
            _ => Some(State::Revoked),
        },
        Event::StartFailed => match state {
            State::Connecting => Some(State::Error),
            State::Reconnecting => Some(State::Reconnecting),
            _ => None,
        },
    }
}

/// Every `(state, event, next)` cell of the oracle, in `ALL` × `ALL` order.
pub fn android_vpn_transition_rows(
) -> Vec<(AndroidVpnState, AndroidVpnEvent, Option<AndroidVpnState>)> {
    let mut rows = Vec::with_capacity(AndroidVpnState::ALL.len() * AndroidVpnEvent::ALL.len());
    for state in AndroidVpnState::ALL {
        for event in AndroidVpnEvent::ALL {
            rows.push((state, event, android_vpn_transition(state, event)));
        }
    }
    rows
}

/// Checked-in fixture document produced by the oracle (never written by tests).
pub fn android_vpn_fixture_document() -> serde_json::Value {
    let transitions: Vec<serde_json::Value> = android_vpn_transition_rows()
        .into_iter()
        .map(|(state, event, next)| {
            serde_json::json!({
                "from": state.as_str(),
                "event": event.as_str(),
                "to": next.map(AndroidVpnState::as_str),
            })
        })
        .collect();
    serde_json::json!({
        "version": 1,
        "single_writer": "FractureVpnService",
        "plugin_permission_writes": ["permission_required", "permission_denied"],
        "states": AndroidVpnState::ALL.iter().map(|state| state.as_str()).collect::<Vec<_>>(),
        "events": AndroidVpnEvent::ALL.iter().map(|event| event.as_str()).collect::<Vec<_>>(),
        "transitions": transitions,
        "writer_entries": [
            {"state":"no_subscription","writer":"AndroidVpnPlugin.startVpn|FractureVpnService.onStartCommand","cause":"empty_config"},
            {"state":"another_vpn_active","writer":"FractureVpnService","cause":"establish_failed"},
            {"state":"xray_runtime_missing","writer":"FractureVpnService|XrayRuntime","cause":"runtime_not_bundled"},
        ],
    })
}

/// Canonical path of the hand-maintained VPN transition fixture.
#[must_use]
pub fn android_vpn_fixture_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../apps/fracture-multiplatform/gen/android/app/src/test/resources/vpn_transitions.json",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_spec_with_metrics_port_still_loads() {
        let legacy = r#"{"configJson":"{}","preflightConfigJson":"{}","metricsPort":12434,
            "inboundTag":"tun-in","mtu":9000,"dnsServers":["1.1.1.1"],"tunAddressV4":"10.8.0.2",
            "tunAddressV6":null,"logLevel":"info","sessionId":"s"}"#;
        let spec: XraySessionSpec = serde_json::from_str(legacy).expect("legacy spec");
        assert_eq!(spec.mtu, 9000);
        assert!(spec.active_outbound.is_none());
        assert!(spec.relay_egress_budget.is_none());
    }

    #[test]
    fn xray_session_spec_uses_camel_case_on_the_wire() {
        let spec = XraySessionSpec {
            config_json: "{}".to_string(),
            preflight_config_json: "{}".to_string(),
            inbound_tag: crate::consts::net::TUNNEL_INBOUND_TAG.to_string(),
            mtu: 9000,
            dns_servers: vec!["1.1.1.1".to_string()],
            tun_address_v4: "10.8.0.2".to_string(),
            tun_address_v6: Some("fd00::2".to_string()),
            log_level: "info".to_string(),
            session_id: "11111111-1111-4111-8111-111111111111".to_string(),
            active_outbound: Some("proxy".to_string()),
            relay_egress_targets: Vec::new(),
            relay_egress_budget: Some(RelayEgressBudget {
                total_ms: 45_000,
                per_target_ms: 24_000,
            }),
        };
        let value = serde_json::to_value(&spec).expect("serialize spec");
        assert!(value.get("configJson").is_some());
        assert!(value.get("preflightConfigJson").is_some());
        assert!(value.get("metricsPort").is_none());
        assert!(value.get("inboundTag").is_some());
        assert!(value.get("dnsServers").is_some());
        assert!(value.get("tunAddressV4").is_some());
        assert!(value.get("sessionId").is_some());
        assert_eq!(
            value["relayEgressBudget"],
            serde_json::json!({"totalMs": 45_000, "perTargetMs": 24_000})
        );
        assert!(value.get("activeOutbound").is_some());
        assert!(value.get("config_json").is_none());
    }

    #[test]
    fn android_vpn_status_event_defaults_optional_fields() {
        let value = serde_json::json!({
            "state": "connected",
            "seq": 4,
        });
        let event: AndroidVpnStatusEvent =
            serde_json::from_value(value).expect("deserialize status event");
        assert_eq!(event.state, AndroidVpnState::Connected);
        assert_eq!(event.seq, 4);
        assert_eq!(event.session_id, None);
        assert_eq!(event.message, None);
        assert_eq!(event.updated_at_ms, 0);
        assert_eq!(event.connect_method, None);
    }

    #[test]
    fn acl_identifiers_match_inline_plugin_contract() {
        assert_eq!(ANDROID_VPN_PLUGIN_NAME, "android-vpn");
        assert_eq!(ANDROID_VPN_PERMISSION_DEFAULT, "android-vpn:default");
        assert_eq!(ANDROID_SETTINGS_PLUGIN_NAME, "android-settings");
        assert_eq!(
            ANDROID_SETTINGS_PERMISSION_DEFAULT,
            "android-settings:default"
        );
        assert_eq!(
            ANDROID_INLINE_PLUGIN_COMMANDS,
            ["registerListener", "removeListener"]
        );
    }
}
