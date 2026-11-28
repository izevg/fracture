//! Cross-profile parity: proxy outbound `streamSettings` must not depend on the
//! inbound profile (only `sockopt.interface` may differ) and must be deterministic.

use proxy_core::{build_xray_config, TransportTuningConfig, XrayBuildInput, XrayInboundProfile};
use serde_json::Value;

const UUID: &str = "11111111-1111-1111-1111-111111111111";
const PBK: &str = "kXaExRkDbOe9iLXO3AZpsNyvKbwNyCGWNuGNeDtII1Y";

fn links() -> Vec<String> {
    let host = "proxy.example.test";
    vec![
        format!("vless://{UUID}@{host}:443?type=xhttp&security=reality&pbk={PBK}&sni={host}&fp=randomized&path=/x&mode=auto"),
        format!("vless://{UUID}@{host}:443?type=tcp&security=reality&pbk={PBK}&sni={host}&fp=random"),
        format!("vless://{UUID}@{host}:443?type=xhttp&security=tls&sni={host}&fp=randomized&path=/x&mode=auto"),
        format!("vless://{UUID}@{host}:443?type=ws&security=tls&sni={host}&fp=RandomizedNoALPN&path=/ws&host={host}"),
    ]
}

fn profiles() -> Vec<XrayInboundProfile> {
    vec![
        XrayInboundProfile::AndroidTun,
        XrayInboundProfile::DesktopTun {
            name: "utun10".into(),
            mtu: 1500,
            ipv6: false,
        },
        XrayInboundProfile::DesktopMixed,
    ]
}

fn stream_settings(link: &str, profile: XrayInboundProfile) -> Vec<Value> {
    let links = vec![link.to_string()];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: profile,
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: Some("en0"),
        connect_overlay: None,
    };
    let config = build_xray_config(&input).expect("build").config;
    config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["tag"].as_str().is_some_and(|t| t.starts_with("proxy-")))
        .map(|o| {
            let mut ss = o["streamSettings"].clone();
            if let Some(sock) = ss.get_mut("sockopt").and_then(Value::as_object_mut) {
                sock.remove("interface");
                if sock.is_empty() {
                    ss.as_object_mut().unwrap().remove("sockopt");
                }
            }
            ss
        })
        .collect()
}

fn assert_deterministic(ss: &Value) {
    for key in ["tlsSettings", "realitySettings"] {
        if let Some(fp) = ss[key].get("fingerprint").and_then(Value::as_str) {
            assert!(
                !fp.to_ascii_lowercase().starts_with("random"),
                "random fp in {key}"
            );
        }
        for forbidden in ["minVersion", "maxVersion", "cipherSuites"] {
            assert!(ss[key].get(forbidden).is_none(), "{forbidden} in {key}");
        }
    }
}

#[test]
fn proxy_stream_settings_match_across_profiles() {
    for link in links() {
        let all: Vec<_> = profiles()
            .into_iter()
            .map(|p| stream_settings(&link, p))
            .collect();
        assert!(!all[0].is_empty(), "no proxy outbound for {link}");
        assert_eq!(all[0], all[1], "AndroidTun vs DesktopTun: {link}");
        assert_eq!(all[0], all[2], "AndroidTun vs DesktopMixed: {link}");
        for ss in &all[0] {
            assert_deterministic(ss);
        }
    }
}

#[test]
fn tls_links_pin_default_fingerprint() {
    let ss = stream_settings(&links()[2], XrayInboundProfile::DesktopMixed);
    assert_eq!(ss[0]["tlsSettings"]["fingerprint"], "firefox");
}
