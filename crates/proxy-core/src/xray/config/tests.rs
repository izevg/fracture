use super::*;
use crate::config::rules::{BypassEntry, RuleKind, WhitelistEntry};
use crate::profile::features::{FeatureState, ProfileFeature};

#[test]
fn first_proxy_outbound_tag_skips_utility_outbounds() {
    let config = serde_json::json!({
        "outbounds": [
            {"tag": "direct", "protocol": "freedom"},
            {"tag": "block", "protocol": "blackhole"},
            {"protocol": "vless"},
            {"tag": "dns-out", "protocol": "dns"},
            {"tag": "proxy-a", "protocol": "vless"},
            {"tag": "proxy-b", "protocol": "trojan"},
        ]
    });
    assert_eq!(
        first_proxy_outbound_tag(&config).as_deref(),
        Some("proxy-a")
    );
    assert_eq!(first_proxy_outbound_tag(&serde_json::json!({})), None);
}

fn reality_link(host: &str) -> String {
    format!(
        "vless://11111111-1111-1111-1111-111111111111@{host}:443?type=tcp&security=reality&pbk=test-pbk&sni={host}"
    )
}

fn xhttp_link(host: &str) -> String {
    format!(
        "vless://22222222-2222-2222-2222-222222222222@{host}:443?type=xhttp&security=tls&path=/&host={host}"
    )
}

fn ws_link(host: &str) -> String {
    format!(
        "vless://33333333-3333-3333-3333-333333333333@{host}:443?type=ws&security=tls&path=/&host={host}"
    )
}

#[test]
fn metrics_listen_port_offsets_inbound_port() {
    assert_eq!(metrics_listen_port(12_333).expect("valid inbound"), 12_434);
    assert_eq!(
        metrics_listen_port(0).unwrap_err().kind,
        crate::error::IpcErrorKind::InvalidInput
    );
    assert_eq!(
        metrics_listen_port(MAX_INBOUND_PORT_FOR_METRICS + 1)
            .unwrap_err()
            .kind,
        crate::error::IpcErrorKind::InvalidInput
    );
    assert_eq!(
        metrics_listen_port(MAX_INBOUND_PORT_FOR_METRICS).expect("max inbound"),
        u16::MAX
    );
}

#[test]
fn build_xray_config_includes_telemetry_keys() {
    let links = vec![reality_link("reality.example.com")];
    let input = XrayBuildInput {
        port: 12_333,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    let config = &result.config;

    assert!(config.get("stats").is_some());
    assert_eq!(config["policy"]["system"]["statsInboundUplink"], true);
    assert_eq!(config["policy"]["system"]["statsInboundDownlink"], true);
    assert_eq!(config["policy"]["system"]["statsOutboundUplink"], true);
    assert_eq!(config["policy"]["system"]["statsOutboundDownlink"], true);
    assert_eq!(config["metrics"]["tag"], METRICS_INBOUND_TAG);
    assert_eq!(config["metrics"]["listen"], "127.0.0.1:12434");
    assert!(config.get("burstObservatory").is_some());
}

#[test]
fn build_xray_config_produces_expected_structure() {
    let links = vec![
        reality_link("reality.example.com"),
        xhttp_link("xhttp.example.com"),
        ws_link("ws.example.com"),
    ];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    assert_eq!(result.profile_count, 3);
    assert!(result.skipped_errors.is_empty());
    assert_eq!(result.capabilities.supported_profile_count, 3);
    assert_eq!(result.capabilities.profiles.len(), 3);

    let config = &result.config;
    assert_eq!(config["inbounds"][0]["protocol"], "mixed");
    assert_eq!(config["inbounds"][0]["port"], 12_334);
    assert!(config.get("burstObservatory").is_some());
    assert_eq!(
        config["routing"]["balancers"][0]["strategy"]["type"],
        "leastLoad"
    );
    assert_eq!(config["outbounds"].as_array().unwrap().len(), 5);
}

fn mixed_input(links: Vec<String>) -> XrayBuildInput<'static> {
    build_input(links, XrayInboundProfile::DesktopMixed)
}

#[test]
fn single_outbound_has_no_balancer_and_routes_directly() {
    let whitelist = vec![WhitelistEntry::new("proxy.example.com", RuleKind::Domain)];
    let mut input = mixed_input(vec![xhttp_link("xhttp.example.com")]);
    input.whitelist = &whitelist;

    let config = build_xray_config(&input).unwrap().config;
    assert!(config["routing"].get("balancers").is_none());
    // Metrics ping still comes from the observatory.
    assert_eq!(config["burstObservatory"]["subjectSelector"][0], "proxy-");

    let rules = config["routing"]["rules"].as_array().unwrap();
    let proxied: Vec<&Value> = rules
        .iter()
        .filter(|rule| {
            rule["outboundTag"]
                .as_str()
                .is_some_and(|t| t.starts_with("proxy-"))
        })
        .collect();
    assert_eq!(proxied.len(), 2, "whitelist rule + catch-all");
    for rule in rules {
        assert!(
            rule.get("balancerTag").is_none(),
            "stale balancerTag: {rule}"
        );
    }
}

#[test]
fn multi_outbound_balancer_has_no_baselines_and_3s_max_rtt() {
    let config = build_xray_config(&mixed_input(vec![
        reality_link("reality.example.com"),
        xhttp_link("xhttp.example.com"),
        ws_link("ws.example.com"),
    ]))
    .unwrap()
    .config;

    let balancer = &config["routing"]["balancers"][0];
    assert_eq!(balancer["tag"], "proxy-auto");
    let settings = &balancer["strategy"]["settings"];
    assert_eq!(settings["maxRTT"], "3s");
    assert_eq!(settings["expected"], 1);
    assert!(settings.get("baselines").is_none());
    assert_eq!(settings["costs"].as_array().unwrap().len(), 3);

    let rules = config["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules.last().unwrap()["balancerTag"], "proxy-auto");
    assert!(rules.last().unwrap().get("outboundTag").is_none());
}

#[test]
fn build_xray_config_adds_whitelist_and_bypass_rules() {
    let links = vec![reality_link("reality.example.com")];
    let whitelist = vec![WhitelistEntry::new("proxy.example.com", RuleKind::Domain)];
    let bypass = vec![BypassEntry::new("10.20.0.0/16", RuleKind::Cidr)];

    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &whitelist,
        bypass: &bypass,
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    let rules = result.config["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 5);
    // One proxy outbound -> rules target it directly, no balancer.
    assert_eq!(rules[0]["outboundTag"], "proxy-reality-1");
    assert!(rules[0].get("balancerTag").is_none());
    assert_eq!(rules[0]["domain"][0], "proxy.example.com");
    assert_eq!(rules[1]["outboundTag"], "direct");
    assert_eq!(rules[1]["ip"][0], "10.20.0.0/16");
    assert_eq!(rules[4]["outboundTag"], "proxy-reality-1");
    assert!(rules[4].get("balancerTag").is_none());
}

#[test]
fn build_xray_config_prefers_reality_fallback_tag() {
    let links = vec![
        ws_link("ws.example.com"),
        reality_link("reality.example.com"),
    ];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    assert_eq!(
        result.config["routing"]["balancers"][0]["fallbackTag"],
        "proxy-reality-1"
    );
}

#[test]
fn build_xray_config_empty_links_returns_no_profiles_error() {
    let input = XrayBuildInput {
        port: 12_334,
        links: vec![],
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let error = build_xray_config(&input).unwrap_err();
    assert_eq!(error.code, "subscription.no_profiles");
}

#[test]
fn build_xray_config_skips_invalid_links_and_collects_errors() {
    let links = vec![
        "not-a-link".to_string(),
        reality_link("reality.example.com"),
    ];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    assert_eq!(result.profile_count, 1);
    assert_eq!(result.skipped_errors.len(), 1);
    assert_eq!(result.capabilities.supported_profile_count, 1);
    assert_eq!(result.capabilities.skipped_errors.len(), 1);
}

#[test]
fn build_xray_config_all_invalid_links_returns_no_profiles() {
    let links = vec!["bad".to_string(), "also-bad".to_string()];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let error = build_xray_config(&input).unwrap_err();
    assert_eq!(error.code, "subscription.no_profiles");
    assert!(error.debug_context.is_some());
}

#[test]
fn build_xray_config_android_tun_inbound_and_routing_tag() {
    let links = vec![reality_link("reality.example.com")];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::AndroidTun,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    let config = &result.config;
    assert_eq!(config["inbounds"][0]["protocol"], "tun");
    assert_eq!(config["inbounds"][0]["tag"], TUNNEL_INBOUND_TAG);

    let rules = config["routing"]["rules"].as_array().unwrap();
    let inbound_rule = rules
        .iter()
        .find(|rule| {
            rule.get("inboundTag")
                .and_then(|tags| tags.get(0))
                .and_then(Value::as_str)
                == Some(TUNNEL_INBOUND_TAG)
        })
        .expect("inbound routing rule");
    assert_eq!(inbound_rule["inboundTag"][0], TUNNEL_INBOUND_TAG);
}

#[test]
fn build_xray_config_android_tun_breaks_dns_chicken_egg() {
    let links = vec![xhttp_link("fam-access.example.com")];
    let result = build_xray_config(&build_input(links, XrayInboundProfile::AndroidTun)).unwrap();
    let config = &result.config;

    assert_eq!(config["routing"]["domainStrategy"], "IPIfNonMatch");
    assert_eq!(config["dns"]["tag"], TUNNEL_DNS_INTERNAL_TAG);
    assert_eq!(config["dns"]["queryStrategy"], "UseIP");
    assert!(config["dns"]["servers"].as_array().unwrap().len() >= 2);

    let outbound_tags: Vec<&str> = config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|outbound| outbound.get("tag").and_then(Value::as_str))
        .collect();
    assert!(outbound_tags.contains(&TUNNEL_DNS_OUT_TAG));
    assert!(outbound_tags.contains(&"direct"));

    let rules = config["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules[0]["inboundTag"][0], TUNNEL_DNS_INTERNAL_TAG);
    assert_eq!(rules[0]["network"], "tcp");
    assert!(rules[0]["outboundTag"]
        .as_str()
        .unwrap()
        .starts_with("proxy-"));
    assert_eq!(rules[1]["inboundTag"][0], TUNNEL_DNS_INTERNAL_TAG);
    assert_eq!(rules[1]["outboundTag"], "direct");
    assert_eq!(rules[2]["port"], "53");
    assert_eq!(rules[2]["outboundTag"], TUNNEL_DNS_OUT_TAG);
}

#[test]
fn build_xray_config_desktop_has_no_android_dns_bootstrap() {
    let links = vec![reality_link("reality.example.com")];
    let result = build_xray_config(&build_input(links, XrayInboundProfile::DesktopMixed)).unwrap();
    let config = &result.config;

    assert_eq!(config["routing"]["domainStrategy"], "AsIs");
    assert!(config.get("dns").is_none());
    let outbound_tags: Vec<&str> = config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|outbound| outbound.get("tag").and_then(Value::as_str))
        .collect();
    assert!(!outbound_tags.contains(&TUNNEL_DNS_OUT_TAG));
}

#[test]
fn build_proxy_outbound_assigns_tag_and_descriptor() {
    let mut counters = [0u32; 3];
    let link = reality_link("reality.example.com");
    let (outbound, descriptor) = build_proxy_outbound(&link, &mut counters).unwrap();

    assert_eq!(outbound["tag"], "proxy-reality-1");
    assert_eq!(descriptor.tag, "proxy-reality-1");
    assert!(descriptor.supported);
}

fn build_input(links: Vec<String>, profile: XrayInboundProfile) -> XrayBuildInput<'static> {
    XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: profile,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: None,
        bind_interface: None,
        connect_overlay: None,
    }
}

fn feature_state(result: &XrayBuildResult, feature: ProfileFeature) -> FeatureState {
    result
        .capabilities
        .aggregate_features
        .iter()
        .find(|entry| entry.feature == feature)
        .map(|entry| entry.state)
        .expect("feature in aggregate")
}

#[test]
fn build_xray_config_capabilities_reality_xhttp_ws() {
    let links = vec![
        reality_link("reality.example.com"),
        xhttp_link("xhttp.example.com"),
        ws_link("ws.example.com"),
    ];
    let result = build_xray_config(&build_input(links, XrayInboundProfile::DesktopMixed)).unwrap();

    assert_eq!(result.capabilities.profiles.len(), 3);
    assert_eq!(result.capabilities.supported_profile_count, 3);
    assert_eq!(result.capabilities.unsupported_profile_count, 0);
    assert_eq!(
        feature_state(&result, ProfileFeature::SecurityReality),
        FeatureState::Available
    );
    assert_eq!(
        feature_state(&result, ProfileFeature::TransportXhttp),
        FeatureState::Available
    );
    assert_eq!(
        feature_state(&result, ProfileFeature::TransportWs),
        FeatureState::Available
    );
    assert_eq!(
        feature_state(&result, ProfileFeature::SecurityTls),
        FeatureState::Available
    );
    assert!(result
        .capabilities
        .available_tuning_profiles
        .contains(&"xhttp_stream_up".to_string()));
}

#[test]
fn build_xray_config_skips_unsupported_transport() {
    let grpc_link =
        "vless://11111111-1111-1111-1111-111111111111@host:443?type=grpc&security=tls".to_string();
    let links = vec![grpc_link, reality_link("reality.example.com")];
    let result = build_xray_config(&build_input(links, XrayInboundProfile::DesktopMixed)).unwrap();

    assert_eq!(result.profile_count, 1);
    assert_eq!(result.skipped_errors.len(), 1);
    assert!(result.skipped_errors[0].contains("grpc"));

    assert_eq!(result.capabilities.profiles.len(), 2);
    assert_eq!(result.capabilities.supported_profile_count, 1);
    assert_eq!(result.capabilities.unsupported_profile_count, 1);
    assert!(!result.capabilities.profiles[0].supported);

    let outbound_tags: Vec<&str> = result.config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|outbound| outbound.get("tag").and_then(Value::as_str))
        .collect();
    assert!(!outbound_tags.iter().any(|tag| tag.contains("unsupported")));
    assert!(!outbound_tags.iter().any(|tag| tag.contains("grpc")));
}

#[test]
fn build_xray_config_routes_traffic_to_the_selected_profile() {
    let links = vec![
        reality_link("reality.example.com"),
        ws_link("ws.example.com"),
    ];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: Some("proxy-ws-1"),
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    let routing = &result.config["routing"];
    assert_eq!(
        routing["rules"].as_array().unwrap().last().unwrap()["outboundTag"],
        "proxy-ws-1"
    );
    assert!(routing.get("balancers").is_none());
    assert_eq!(result.profile_count, 2);
}

#[test]
fn build_xray_config_invalid_selected_falls_back_to_preferred() {
    let links = vec![
        ws_link("ws.example.com"),
        reality_link("reality.example.com"),
    ];
    let input = XrayBuildInput {
        port: 12_334,
        links,
        whitelist: &[],
        bypass: &[],
        inbound_profile: XrayInboundProfile::DesktopMixed,
        transport_tuning: crate::xray::tuning::TransportTuningConfig::default(),
        selected_profile_tag: Some("proxy-nonexistent-1"),
        bind_interface: None,
        connect_overlay: None,
    };

    let result = build_xray_config(&input).unwrap();
    assert_eq!(
        result.config["routing"]["balancers"][0]["fallbackTag"],
        "proxy-reality-1"
    );
}

#[test]
fn build_xray_config_same_capabilities_desktop_and_android() {
    let links = vec![
        reality_link("reality.example.com"),
        xhttp_link("xhttp.example.com"),
        ws_link("ws.example.com"),
    ];

    let desktop = build_xray_config(&build_input(
        links.clone(),
        XrayInboundProfile::DesktopMixed,
    ))
    .unwrap();
    let android = build_xray_config(&build_input(links, XrayInboundProfile::AndroidTun)).unwrap();

    assert_eq!(desktop.capabilities, android.capabilities);
    assert_ne!(
        desktop.config["inbounds"][0]["protocol"],
        android.config["inbounds"][0]["protocol"]
    );
}

#[test]
fn validation_view_strips_only_tun_inbounds() {
    let config = serde_json::json!({
        "inbounds": [
            {"tag": "tun-in", "protocol": "tun", "settings": {"name": "utun10"}},
            {"tag": "mixed-in", "protocol": "mixed", "port": 12334}
        ],
        "outbounds": [{"tag": "direct", "protocol": "freedom"}]
    });
    assert!(has_tun_inbound(&config));
    let view = validation_view(&config);
    assert!(!has_tun_inbound(&view));
    assert_eq!(
        view,
        serde_json::json!({
            "inbounds": [{"tag": "mixed-in", "protocol": "mixed", "port": 12334}],
            "outbounds": [{"tag": "direct", "protocol": "freedom"}]
        })
    );
    // The source config is untouched.
    assert!(has_tun_inbound(&config));
}
