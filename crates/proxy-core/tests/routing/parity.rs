//! BE-11: the same rules must yield the same routing section on desktop and Android
//! (except Android-only DNS rules and the inbound tag of the final catch-all).

use proxy_core::xray::config::{TUNNEL_DNS_INTERNAL_TAG, TUNNEL_DNS_OUT_TAG};
use proxy_core::{
    build_xray_config, parse_subscription_links, BypassEntry, RuleKind, TransportTuningConfig,
    WhitelistEntry, XrayBuildInput, XrayInboundProfile,
};
use serde_json::Value;

const LINK: &str = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=reality.example.com#node";

fn routing_rules(profile: XrayInboundProfile) -> Vec<Value> {
    let whitelist = vec![
        WhitelistEntry::new("proxy.example.com", RuleKind::Domain),
        WhitelistEntry::new("203.0.113.7", RuleKind::Ip),
    ];
    let bypass = vec![
        BypassEntry::new("10.20.0.0/16", RuleKind::Cidr),
        BypassEntry::new("bank.example", RuleKind::Domain),
    ];
    let input = XrayBuildInput {
        port: 12_334,
        links: parse_subscription_links(LINK),
        whitelist: &whitelist,
        bypass: &bypass,
        inbound_profile: profile,
        transport_tuning: TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };
    let result = build_xray_config(&input).expect("build config");
    result.config["routing"]["rules"]
        .as_array()
        .expect("rules array")
        .clone()
}

fn is_android_dns_rule(rule: &Value) -> bool {
    let internal = rule["inboundTag"]
        .as_array()
        .is_some_and(|tags| tags.iter().any(|t| t == TUNNEL_DNS_INTERNAL_TAG));
    internal || rule["outboundTag"] == TUNNEL_DNS_OUT_TAG
}

#[test]
fn desktop_and_android_share_user_routing_rules() {
    let desktop = routing_rules(XrayInboundProfile::DesktopMixed);
    let android = routing_rules(XrayInboundProfile::AndroidTun);

    let android_shared: Vec<&Value> = android
        .iter()
        .filter(|rule| !is_android_dns_rule(rule))
        .collect();
    assert_eq!(android_shared.len(), desktop.len(), "rule count differs");

    // Everything but the final catch-all (inbound tag differs) must be identical.
    let last = desktop.len() - 1;
    for (index, (a, d)) in android_shared.iter().zip(desktop.iter()).enumerate() {
        if index == last {
            assert_eq!(a["balancerTag"], d["balancerTag"]);
            assert_eq!(a["outboundTag"], d["outboundTag"]);
            assert_ne!(a["inboundTag"], d["inboundTag"]);
        } else {
            assert_eq!(*a, d, "rule {index} differs");
        }
    }

    // Sanity: user rules actually present (not both empty).
    let text = serde_json::to_string(&desktop).expect("serialize");
    assert!(text.contains("proxy.example.com"));
    assert!(text.contains("10.20.0.0/16"));
}
