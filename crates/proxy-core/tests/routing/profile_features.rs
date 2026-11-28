//! Integration tests for profile capabilities in Xray config builds.

use proxy_core::profile::features::{
    FeatureState, ProfileFeature, ProfileSecurity, ProfileTransport,
};
use proxy_core::{build_xray_config, XrayBuildInput, XrayInboundProfile};

fn reality_link(host: &str) -> String {
    format!(
        "vless://11111111-1111-1111-1111-111111111111@{host}:443?type=tcp&security=reality&pbk=test-pbk&sni={host}&flow=xtls-rprx-vision#{host}"
    )
}

fn xhttp_link(host: &str) -> String {
    format!(
        "vless://22222222-2222-2222-2222-222222222222@{host}:443?type=xhttp&security=reality&path=/stream/v1&mode=stream-up&host={host}&pbk=test-pbk"
    )
}

fn ws_link(host: &str) -> String {
    format!(
        "vless://33333333-3333-3333-3333-333333333333@{host}:443?type=ws&security=tls&path=/ws-path&host=ws-host.{host}&sni=ws-sni.{host}&fp=chrome#WS%20{host}"
    )
}

fn input(links: Vec<String>) -> XrayBuildInput<'static> {
    XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: proxy_core::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    }
}

#[test]
fn capabilities_include_all_supported_profile_descriptors() {
    let links = vec![
        reality_link("reality.example.com"),
        xhttp_link("xhttp.example.com"),
        ws_link("ws.example.com"),
    ];
    let result = build_xray_config(&input(links)).unwrap();

    assert_eq!(result.capabilities.profiles.len(), 3);
    assert!(result
        .capabilities
        .profiles
        .iter()
        .all(|profile| profile.supported));

    let transports: Vec<ProfileTransport> = result
        .capabilities
        .profiles
        .iter()
        .map(|profile| profile.transport)
        .collect();
    assert!(transports.contains(&ProfileTransport::Tcp));
    assert!(transports.contains(&ProfileTransport::Xhttp));
    assert!(transports.contains(&ProfileTransport::Ws));
}

#[test]
fn capabilities_aggregate_transport_features_without_secrets() {
    let links = vec![
        reality_link("reality.example.com"),
        xhttp_link("xhttp.example.com"),
        ws_link("ws.example.com"),
    ];
    let result = build_xray_config(&input(links)).unwrap();
    let json = serde_json::to_string(&result.capabilities).unwrap();

    assert!(!json.contains("pbk"));
    assert!(!json.contains("11111111-1111-1111-1111-111111111111"));

    let xhttp = result
        .capabilities
        .aggregate_features
        .iter()
        .find(|entry| entry.feature == ProfileFeature::TransportXhttp)
        .expect("xhttp feature");
    assert_eq!(xhttp.state, FeatureState::Available);

    let reality = result
        .capabilities
        .profiles
        .iter()
        .find(|profile| profile.security == ProfileSecurity::Reality)
        .expect("reality profile");
    assert!(reality.features.contains(&ProfileFeature::FlowVision));
}

#[test]
fn unsupported_grpc_profile_skipped_from_outbounds_but_tracked_in_capabilities() {
    let grpc =
        "vless://11111111-1111-1111-1111-111111111111@host:443?type=grpc&security=tls".to_string();
    let links = vec![grpc, reality_link("reality.example.com")];
    let result = build_xray_config(&input(links)).unwrap();

    assert_eq!(result.profile_count, 1);
    assert_eq!(result.capabilities.supported_profile_count, 1);
    assert_eq!(result.capabilities.unsupported_profile_count, 1);
    assert_eq!(result.skipped_errors.len(), 1);

    let proxy_outbounds: Vec<&str> = result.config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|outbound| outbound.get("tag").and_then(|tag| tag.as_str()))
        .filter(|tag| tag.starts_with("proxy-"))
        .collect();
    assert_eq!(proxy_outbounds.len(), 1);
    assert_eq!(proxy_outbounds[0], "proxy-reality-1");
}
