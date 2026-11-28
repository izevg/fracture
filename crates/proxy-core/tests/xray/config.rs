//! Integration tests for subscription decoding and Xray config generation.

use base64::Engine;
use proxy_core::protocol::subscription_body::decode_subscription_body;
use proxy_core::{
    build_xray_config, parse_subscription_links, RuleKind, WhitelistEntry, XrayBuildInput,
    XrayInboundProfile,
};

fn reality_link(host: &str) -> String {
    format!(
        "vless://11111111-1111-1111-1111-111111111111@{host}:443?type=tcp&security=reality&pbk=test-pbk&sni={host}"
    )
}

#[test]
fn decode_subscription_body_from_base64_fixture() {
    let links = [
        reality_link("one.example.com"),
        reality_link("two.example.com"),
    ]
    .join("\n");
    let encoded = base64::engine::general_purpose::URL_SAFE.encode(links.as_bytes());

    let decoded = decode_subscription_body(&encoded);
    assert_eq!(decoded.len(), 2);
    assert_eq!(parse_subscription_links(&encoded).len(), 2);
}

#[test]
fn build_xray_config_integration_smoke() {
    let links = vec![
        reality_link("reality.example.com"),
        "vless://22222222-2222-2222-2222-222222222222@xhttp.example.com:443?type=xhttp&security=tls&path=/&host=xhttp.example.com".to_string(),
    ];

    let whitelist = vec![WhitelistEntry::new(
        "needs-proxy.example.com",
        RuleKind::Domain,
    )];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &whitelist,
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: proxy_core::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).expect("config should build");
    let config = &result.config;

    assert_eq!(config["inbounds"][0]["protocol"], "mixed");
    assert_eq!(config["burstObservatory"]["subjectSelector"][0], "proxy-");
    assert_eq!(
        config["routing"]["balancers"][0]["strategy"]["type"],
        "leastLoad"
    );
    assert_eq!(result.profile_count, 2);
}

#[test]
fn build_xray_config_rejects_empty_subscription() {
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: proxy_core::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let error = build_xray_config(&input).expect_err("empty subscription must fail");
    assert_eq!(error.code, "subscription.no_profiles");
}
