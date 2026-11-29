use proxy_core::state::status::TunnelStatus;
use proxy_core::{ConnectionMode, EngineStatus, ProxyStatus};

use super::*;

#[test]
fn downloads_use_the_listening_mixed_port_in_proxy_mode() {
    let mut status = StatusSnapshot {
        engine: EngineStatus {
            running: true,
            listening: true,
            port: 12345,
            ..Default::default()
        },
        proxy: ProxyStatus {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };

    assert_eq!(local_proxy_port(&status), Some(12345));
    status.mode = ConnectionMode::Tunnel;
    assert_eq!(local_proxy_port(&status), None);
    status.mode = ConnectionMode::Proxy;
    status.engine.listening = false;
    assert_eq!(local_proxy_port(&status), None);
}

#[test]
fn removal_of_fracture_routes_and_dns_is_checked_after_disconnect() {
    let mut status = StatusSnapshot::default();
    assert!(!has_connection_state(&status));

    status.tunnel = Some(TunnelStatus {
        dns_overridden: true,
        ..Default::default()
    });
    assert!(has_connection_state(&status));
    status.tunnel = Some(TunnelStatus {
        routes_applied: true,
        ..Default::default()
    });
    assert!(has_connection_state(&status));
    status.tunnel = Some(TunnelStatus::default());
    assert!(!has_connection_state(&status));
}

#[test]
fn appimage_accepts_an_external_service_from_the_same_stable_series() {
    let release = Version::new(1, 2, 1);

    assert!(appimage_service_compatible("1.2.0", &release));
    assert!(appimage_service_compatible("1.2.1", &release));
    assert!(!appimage_service_compatible("1.1.9", &release));
    assert!(!appimage_service_compatible("1.2.1-rc.1", &release));
    assert!(!appimage_service_compatible("unknown", &release));
}
