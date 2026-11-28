//! SA-02 / FIX-SA Android VPN oracle vs the hand-maintained fixture.
//!
//! The test never writes `vpn_transitions.json`. Regenerate with
//! `cargo run -p proxy-core --example gen_vpn_fixture` or `UPDATE_FIXTURES=1`.

use std::collections::{HashSet, VecDeque};
use std::fs;

use proxy_core::config::mobile::{
    android_vpn_fixture_document, android_vpn_fixture_path, android_vpn_transition,
    AndroidVpnEvent, AndroidVpnState,
};
use proxy_core::xray::config::{build_android_session_spec, ANDROID_TUN_MTU, TUNNEL_DNS_SERVERS};
use proxy_core::{XrayBuildInput, XrayInboundProfile};
use serde_json::{json, Value};

fn checked_in_fixture() -> Value {
    let path = android_vpn_fixture_path();
    let raw = fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "checked-in fixture missing at {}: {error}. Run `cargo run -p proxy-core --example gen_vpn_fixture`",
            path.display()
        )
    });
    serde_json::from_str(&raw).expect("parse vpn_transitions.json")
}

fn maybe_write_fixture(document: &Value) {
    if std::env::var_os("UPDATE_FIXTURES").is_none() {
        return;
    }
    let path = android_vpn_fixture_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create vpn fixture directory");
    }
    let rendered = serde_json::to_string_pretty(document).expect("render fixture") + "\n";
    fs::write(&path, rendered).expect("write vpn_transitions.json");
}

fn reality_link(host: &str) -> String {
    format!(
        "vless://11111111-1111-1111-1111-111111111111@{host}:443?type=tcp&security=reality&pbk=test-pbk&sni={host}"
    )
}

#[test]
fn android_vpn_transition_matrix_matches_checked_in_fixture() {
    let oracle = android_vpn_fixture_document();
    maybe_write_fixture(&oracle);
    let fixture = checked_in_fixture();
    assert_eq!(
        fixture, oracle,
        "vpn_transitions.json drifted from android_vpn_transition; regenerate with `cargo run -p proxy-core --example gen_vpn_fixture` or UPDATE_FIXTURES=1"
    );

    let rows = fixture["transitions"]
        .as_array()
        .expect("transitions array");
    assert_eq!(AndroidVpnState::ALL.len(), 13);
    assert_eq!(AndroidVpnEvent::ALL.len(), 13);
    assert_eq!(rows.len(), 13 * 13);

    let mut seen = HashSet::new();
    for row in rows {
        let from = row["from"].as_str().expect("from");
        let event = row["event"].as_str().expect("event");
        assert!(
            seen.insert((from.to_string(), event.to_string())),
            "duplicate cell"
        );
        let parsed_from: AndroidVpnState =
            serde_json::from_value(json!(from)).expect("state wire tag");
        let parsed_event: AndroidVpnEvent =
            serde_json::from_value(json!(event)).expect("event wire tag");
        let expected =
            android_vpn_transition(parsed_from, parsed_event).map(|state| state.as_str());
        let actual = row["to"].as_str();
        assert_eq!(actual, expected, "{from} + {event}");
    }
    assert_eq!(seen.len(), 169);
}

#[test]
fn stop_requested_never_dead_ends_from_live_or_prepare_states() {
    for state in [
        AndroidVpnState::Preparing,
        AndroidVpnState::Connecting,
        AndroidVpnState::Connected,
        AndroidVpnState::Reconnecting,
    ] {
        assert_eq!(
            android_vpn_transition(state, AndroidVpnEvent::StopRequested),
            Some(AndroidVpnState::Disconnecting),
            "{state:?}"
        );
    }
}

#[test]
fn permission_granted_from_preparing_does_not_start() {
    assert_eq!(
        android_vpn_transition(
            AndroidVpnState::Preparing,
            AndroidVpnEvent::PermissionGranted
        ),
        Some(AndroidVpnState::Disconnected)
    );
}

#[test]
fn start_requested_rejected_over_live_or_in_progress_session() {
    for state in [AndroidVpnState::Connected, AndroidVpnState::Connecting] {
        assert_eq!(
            android_vpn_transition(state, AndroidVpnEvent::StartRequested),
            None,
            "{state:?}"
        );
    }
}

#[test]
fn start_requested_during_disconnecting_is_rejected() {
    // Kotlin REJECT_START_TEARDOWN; the plugin's desire-seq replays START after teardown.
    assert_eq!(
        android_vpn_transition(
            AndroidVpnState::Disconnecting,
            AndroidVpnEvent::StartRequested
        ),
        None
    );
}

#[test]
fn start_requested_from_reconnecting_is_reconnect_accept() {
    assert_eq!(
        android_vpn_transition(
            AndroidVpnState::Reconnecting,
            AndroidVpnEvent::StartRequested
        ),
        Some(AndroidVpnState::Connecting)
    );
}

#[test]
fn start_failed_is_unclassified_outside_connecting_and_reconnecting() {
    for state in AndroidVpnState::ALL {
        let expected = match state {
            AndroidVpnState::Connecting => Some(AndroidVpnState::Error),
            AndroidVpnState::Reconnecting => Some(AndroidVpnState::Reconnecting),
            _ => None,
        };
        assert_eq!(
            android_vpn_transition(state, AndroidVpnEvent::StartFailed),
            expected,
            "{state:?}"
        );
    }
}

#[test]
fn classified_terminals_are_writer_owned_with_exit_and_retry() {
    let document = android_vpn_fixture_document();
    let entries = document["writer_entries"]
        .as_array()
        .expect("writer_entries array");
    for state in [
        AndroidVpnState::NoSubscription,
        AndroidVpnState::AnotherVpnActive,
        AndroidVpnState::XrayRuntimeMissing,
    ] {
        assert!(
            entries.iter().any(|e| e["state"] == state.as_str()),
            "{state:?} missing from writer_entries"
        );
        assert_eq!(
            android_vpn_transition(state, AndroidVpnEvent::TeardownComplete),
            Some(AndroidVpnState::Disconnected),
            "{state:?} exit"
        );
        assert_eq!(
            android_vpn_transition(state, AndroidVpnEvent::StartRequested),
            Some(AndroidVpnState::Connecting),
            "{state:?} retry"
        );
        // Not reachable through the oracle: entry is writer-owned.
        for from in AndroidVpnState::ALL {
            for event in AndroidVpnEvent::ALL {
                assert_ne!(
                    android_vpn_transition(from, event),
                    Some(state),
                    "{from:?} + {event:?} must not enter writer-owned {state:?}"
                );
            }
        }
    }
}

#[test]
fn reconnect_failure_path_gives_up_to_disconnected() {
    assert_eq!(
        android_vpn_transition(
            AndroidVpnState::Reconnecting,
            AndroidVpnEvent::ReconnectGaveUp
        ),
        Some(AndroidVpnState::Disconnected)
    );
    assert_eq!(
        android_vpn_transition(AndroidVpnState::Reconnecting, AndroidVpnEvent::StartFailed),
        Some(AndroidVpnState::Reconnecting)
    );
}

#[test]
fn every_state_has_a_path_to_disconnected() {
    for start in AndroidVpnState::ALL {
        assert!(
            reaches_disconnected(start),
            "{start:?} has no path to disconnected"
        );
    }
}

fn reaches_disconnected(start: AndroidVpnState) -> bool {
    if start == AndroidVpnState::Disconnected {
        return true;
    }
    let mut seen = HashSet::from([start]);
    let mut queue = VecDeque::from([start]);
    while let Some(state) = queue.pop_front() {
        for event in AndroidVpnEvent::ALL {
            let Some(next) = android_vpn_transition(state, event) else {
                continue;
            };
            if next == AndroidVpnState::Disconnected {
                return true;
            }
            if seen.insert(next) {
                queue.push_back(next);
            }
        }
    }
    false
}

#[test]
fn build_android_session_spec_reuses_json_embedded_constants() {
    let links = vec![reality_link("reality.example.com")];
    let input = XrayBuildInput {
        port: 12_333,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: proxy_core::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let spec = build_android_session_spec(&input).expect("android session spec");
    let config: Value = serde_json::from_str(&spec.config_json).expect("config json");

    let preflight: Value = serde_json::from_str(&spec.preflight_config_json).expect("preflight");
    assert!(preflight["inbounds"]
        .as_array()
        .expect("inbounds")
        .iter()
        .all(|inbound| inbound["protocol"] != "tun"));
    assert_eq!(preflight["outbounds"], config["outbounds"]);
    assert_eq!(preflight["routing"], config["routing"]);
    assert_eq!(spec.mtu, ANDROID_TUN_MTU);
    assert_eq!(spec.mtu, config["inbounds"][0]["settings"]["MTU"]);
    assert_eq!(
        spec.inbound_tag,
        proxy_core::consts::net::TUNNEL_INBOUND_TAG
    );
    assert_eq!(spec.inbound_tag, config["inbounds"][0]["tag"]);
    let active = spec.active_outbound.as_deref().expect("active outbound");
    let outbound = config["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .find(|outbound| outbound["tag"] == active)
        .expect("active outbound exists in config");
    assert!(!matches!(
        outbound["protocol"].as_str(),
        Some("freedom" | "blackhole" | "dns")
    ));
    assert!(serde_json::to_value(&spec)
        .expect("spec json")
        .get("metricsPort")
        .is_none());
    assert_eq!(
        spec.dns_servers,
        TUNNEL_DNS_SERVERS
            .iter()
            .map(|server| (*server).to_string())
            .collect::<Vec<_>>()
    );
    let json_dns: Vec<&str> = config["dns"]["servers"]
        .as_array()
        .expect("dns servers")
        .iter()
        .filter_map(|server| {
            server
                .get("address")
                .and_then(Value::as_str)
                .or_else(|| server.as_str())
        })
        .collect();
    for server in &spec.dns_servers {
        assert!(
            json_dns.contains(&server.as_str()),
            "{server} missing in json"
        );
    }
    assert_eq!(spec.log_level, config["log"]["loglevel"]);
    assert_eq!(spec.tun_address_v4, "10.8.0.2");
    assert_eq!(spec.tun_address_v6.as_deref(), Some("fd00::2"));
    assert!(uuid::Uuid::parse_str(&spec.session_id).is_ok());
}

#[test]
fn metrics_listen_port_rejects_zero_and_overflow() {
    let error = proxy_core::metrics_listen_port(0).expect_err("port 0");
    assert_eq!(error.kind, proxy_core::IpcErrorKind::InvalidInput);
    let error = proxy_core::metrics_listen_port(65_435).expect_err("overflow");
    assert_eq!(error.kind, proxy_core::IpcErrorKind::InvalidInput);
}

#[test]
fn android_preflight_config_equals_run_config_minus_tun_inbounds() {
    let input = XrayBuildInput {
        port: 12_333,
        links: vec![reality_link("reality.example.com")],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: proxy_core::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };
    let spec = build_android_session_spec(&input).expect("android session spec");
    let run: Value = serde_json::from_str(&spec.config_json).expect("run json");
    let preflight: Value = serde_json::from_str(&spec.preflight_config_json).expect("preflight");

    let run_inbounds = run["inbounds"].as_array().expect("run inbounds");
    assert!(run_inbounds.iter().any(|i| i["protocol"] == "tun"));
    let pre_inbounds = preflight["inbounds"].as_array().expect("pre inbounds");
    assert!(pre_inbounds.iter().all(|i| i["protocol"] != "tun"));
    let non_tun: Vec<&Value> = run_inbounds
        .iter()
        .filter(|i| i["protocol"] != "tun")
        .collect();
    assert_eq!(pre_inbounds.iter().collect::<Vec<_>>(), non_tun);

    let mut run_rest = run.as_object().expect("run obj").clone();
    let mut pre_rest = preflight.as_object().expect("pre obj").clone();
    run_rest.remove("inbounds");
    pre_rest.remove("inbounds");
    assert_eq!(run_rest, pre_rest, "all non-inbound keys must be identical");
}

/// libXray is in-process on Android: xray's `metrics` app calls `expvar.Publish("stats")`
/// and panics on the second `core.New` in one process. Neither config may carry it.
#[test]
fn android_session_configs_omit_metrics_app() {
    let input = XrayBuildInput {
        port: 12_333,
        links: vec![reality_link("reality.example.com")],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: proxy_core::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };
    let spec = build_android_session_spec(&input).expect("android session spec");
    for json in [&spec.config_json, &spec.preflight_config_json] {
        let config: Value = serde_json::from_str(json).expect("json");
        assert!(config.get("metrics").is_none(), "metrics must be stripped");
        assert!(config.get("stats").is_some(), "stats feature stays");
    }
}
