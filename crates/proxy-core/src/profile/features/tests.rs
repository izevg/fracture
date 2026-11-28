use super::*;
use serde_json;

const REALITY_LINK: &str = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com&fp=chrome&flow=xtls-rprx-vision#My%20Reality%20Node";

#[test]
fn reality_params_build_descriptor_with_flow_vision() {
    let desc = build_profile_descriptor_from_vless_params(
        "proxy-reality-1",
        REALITY_LINK,
        "tcp",
        "reality",
        Some("xtls-rprx-vision"),
        None,
        None,
        Some("sni.example.com"),
        None,
        Some("chrome"),
    );

    assert!(desc.supported);
    assert_eq!(desc.transport, ProfileTransport::Tcp);
    assert_eq!(desc.security, ProfileSecurity::Reality);
    assert!(desc.features.contains(&ProfileFeature::FlowVision));
    assert!(desc.features.contains(&ProfileFeature::SecurityReality));
    assert_eq!(desc.display_name, "My Reality Node");
    assert_eq!(desc.sni.as_deref(), Some("sni.example.com"));
}

#[test]
fn xhttp_stream_up_sets_transport_and_mode() {
    let link = "vless://11111111-1111-1111-1111-111111111111@entry.example.com:443?type=xhttp&security=reality&path=/stream/v1&mode=stream-up&host=entry.example.com";
    let desc = build_profile_descriptor_from_vless_params(
        "proxy-xhttp-1",
        link,
        "xhttp",
        "reality",
        None,
        Some("stream-up"),
        Some("/stream/v1"),
        Some("entry.example.com"),
        Some("entry.example.com"),
        None,
    );

    assert!(desc.supported);
    assert_eq!(desc.transport, ProfileTransport::Xhttp);
    assert_eq!(desc.xhttp_mode.as_deref(), Some("stream-up"));
    assert_eq!(desc.path.as_deref(), Some("/stream/v1"));
    assert!(desc.features.contains(&ProfileFeature::TransportXhttp));
    assert!(desc.features.contains(&ProfileFeature::SecurityReality));
}

#[test]
fn ws_profile_includes_path_host_sni_without_secrets() {
    let link = "vless://11111111-1111-1111-1111-111111111111@ws.example.com:443?type=ws&security=tls&path=/ws-path&host=ws-host.example.com&sni=ws-sni.example.com&fp=chrome#WS%20Profile";
    let desc = build_profile_descriptor_from_vless_params(
        "proxy-ws-1",
        link,
        "ws",
        "tls",
        None,
        None,
        Some("/ws-path"),
        Some("ws-sni.example.com"),
        Some("ws-host.example.com"),
        Some("chrome"),
    );

    assert!(desc.supported);
    assert_eq!(desc.transport, ProfileTransport::Ws);
    assert_eq!(desc.security, ProfileSecurity::Tls);
    assert_eq!(desc.path.as_deref(), Some("/ws-path"));
    assert_eq!(desc.host.as_deref(), Some("ws-host.example.com"));
    assert_eq!(desc.sni.as_deref(), Some("ws-sni.example.com"));
    assert!(desc.features.contains(&ProfileFeature::TransportWs));
    assert!(desc.features.contains(&ProfileFeature::SecurityTls));
    assert_eq!(desc.display_name, "WS Profile");
}

#[test]
fn unsupported_transport_marks_profile_unsupported() {
    let desc = build_profile_descriptor_from_vless_params(
        "proxy-grpc-1",
        "vless://11111111-1111-1111-1111-111111111111@host:443?type=grpc&security=tls",
        "grpc",
        "tls",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    assert!(!desc.supported);
    assert!(!desc.warnings.is_empty());
}

#[test]
fn aggregate_subscription_capabilities_counts_and_tuning() {
    let supported = build_profile_descriptor_from_vless_params(
        "proxy-xhttp-1",
        "vless://uuid@host:443?type=xhttp&security=reality",
        "xhttp",
        "reality",
        None,
        Some("stream-up"),
        None,
        None,
        None,
        None,
    );
    let unsupported = build_profile_descriptor_from_vless_params(
        "proxy-bad-1",
        "vless://uuid@host:443?type=grpc&security=tls",
        "grpc",
        "tls",
        None,
        None,
        None,
        None,
        None,
        None,
    );

    let caps = aggregate_subscription_capabilities(
        vec![supported, unsupported],
        vec!["link 3: unsupported transport".to_string()],
    );

    assert_eq!(caps.supported_profile_count, 1);
    assert_eq!(caps.unsupported_profile_count, 1);
    assert_eq!(caps.skipped_errors.len(), 1);

    let xhttp = caps
        .aggregate_features
        .iter()
        .find(|f| f.feature == ProfileFeature::TransportXhttp)
        .expect("xhttp aggregate");
    assert_eq!(xhttp.state, FeatureState::Available);
    assert_eq!(xhttp.source, FeatureSource::Profile);

    let finalmask = caps
        .aggregate_features
        .iter()
        .find(|f| f.feature == ProfileFeature::MaskingFinalmaskRuntime)
        .expect("finalmask aggregate");
    assert_eq!(finalmask.state, FeatureState::RequiresRuntime);

    assert!(caps
        .available_tuning_profiles
        .contains(&"xhttp_stream_up".to_string()));
    assert!(caps
        .available_tuning_profiles
        .contains(&"xhttp_packet_up".to_string()));
    assert!(!caps
        .available_tuning_profiles
        .contains(&"finalmask_experimental".to_string()));
}

#[test]
fn apply_runtime_capability_gates_enables_finalmask_for_new_xray() {
    let caps = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-reality-1",
            REALITY_LINK,
            "tcp",
            "reality",
            Some("xtls-rprx-vision"),
            None,
            None,
            None,
            None,
            None,
        )],
        vec![],
    );

    let mut gated = caps;
    apply_runtime_capability_gates(&mut gated, Some("Xray 25.10.15 (Custom)"));

    let finalmask = gated
        .aggregate_features
        .iter()
        .find(|f| f.feature == ProfileFeature::MaskingFinalmaskRuntime)
        .expect("finalmask aggregate");
    assert_eq!(finalmask.state, FeatureState::Available);
    assert!(gated
        .available_tuning_profiles
        .contains(&"finalmask_experimental".to_string()));
}

#[test]
fn feature_scope_maps_server_client_and_runtime() {
    assert_eq!(
        ProfileFeature::FlowVision.scope(),
        FeatureScope::ServerShouldSupport
    );
    assert_eq!(
        ProfileFeature::TransportXhttp.scope(),
        FeatureScope::ServerShouldSupport
    );
    assert_eq!(
        ProfileFeature::TransportWs.scope(),
        FeatureScope::ServerShouldSupport
    );
    assert_eq!(
        ProfileFeature::SecurityReality.scope(),
        FeatureScope::ServerShouldSupport
    );
    assert_eq!(
        ProfileFeature::SecurityTls.scope(),
        FeatureScope::ServerShouldSupport
    );

    assert_eq!(ProfileFeature::TunPerApp.scope(), FeatureScope::ClientOnly);
    assert_eq!(ProfileFeature::KillSwitch.scope(), FeatureScope::ClientOnly);
    assert_eq!(
        ProfileFeature::RoutingRules.scope(),
        FeatureScope::ClientOnly
    );

    assert_eq!(
        ProfileFeature::MaskingFinalmaskRuntime.scope(),
        FeatureScope::ClientRuntime
    );
    assert_eq!(
        ProfileFeature::ClientFragmentDirect.scope(),
        FeatureScope::ClientRuntime
    );
    assert_eq!(
        ProfileFeature::CustomOverlay.scope(),
        FeatureScope::ClientRuntime
    );
}

#[test]
fn apply_runtime_capability_gates_enables_finalmask_for_semver_token() {
    let caps = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-reality-1",
            REALITY_LINK,
            "tcp",
            "reality",
            Some("xtls-rprx-vision"),
            None,
            None,
            None,
            None,
            None,
        )],
        vec![],
    );

    let mut gated = caps;
    apply_runtime_capability_gates(&mut gated, Some("25.10.15"));

    let finalmask = gated
        .aggregate_features
        .iter()
        .find(|f| f.feature == ProfileFeature::MaskingFinalmaskRuntime)
        .expect("finalmask aggregate");
    assert_eq!(finalmask.state, FeatureState::Available);
}

#[test]
fn apply_runtime_capability_gates_enables_finalmask_for_pinned_xray_26_3_27() {
    let caps = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-reality-1",
            REALITY_LINK,
            "tcp",
            "reality",
            Some("xtls-rprx-vision"),
            None,
            None,
            None,
            None,
            None,
        )],
        vec![],
    );

    let mut gated = caps;
    apply_runtime_capability_gates(
        &mut gated,
        Some("Xray 26.3.27 (Xray, Penetrates Everything.)"),
    );

    let finalmask = gated
        .aggregate_features
        .iter()
        .find(|f| f.feature == ProfileFeature::MaskingFinalmaskRuntime)
        .expect("finalmask aggregate");
    assert_eq!(finalmask.state, FeatureState::Available);
}

#[test]
fn apply_platform_vpn_permission_gates_enables_tun_and_kill_switch() {
    let caps = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-reality-1",
            REALITY_LINK,
            "tcp",
            "reality",
            Some("xtls-rprx-vision"),
            None,
            None,
            None,
            None,
            None,
        )],
        vec![],
    );

    let mut gated = caps;
    apply_platform_vpn_permission_gates(&mut gated, true);

    for feature in [ProfileFeature::TunPerApp, ProfileFeature::KillSwitch] {
        let entry = gated
            .aggregate_features
            .iter()
            .find(|f| f.feature == feature)
            .expect("platform feature");
        assert_eq!(entry.state, FeatureState::Available);
        assert_eq!(entry.source, FeatureSource::Platform);
    }
}

#[test]
fn display_name_from_vless_url_uses_fragment_and_redacts_secrets() {
    let named = display_name_from_vless_url(REALITY_LINK);
    assert_eq!(named, "My Reality Node");

    let no_fragment = display_name_from_vless_url(
        "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality",
    );
    assert_eq!(no_fragment, "reality.example.com");

    let uuid_only = display_name_from_vless_url(
        "vless://11111111-1111-1111-1111-111111111111@11111111-1111-1111-1111-111111111111:443",
    );
    assert!(uuid_only.is_empty());

    let embedded_uuid = display_name_from_vless_url(
        "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality#Node%2011111111-1111-1111-1111-111111111111",
    );
    assert!(embedded_uuid.is_empty());
}

#[test]
fn xhttp_with_unknown_security_is_unsupported() {
    let desc = build_profile_descriptor_from_vless_params(
        "proxy-xhttp-1",
        "vless://11111111-1111-1111-1111-111111111111@entry.example.com:443?type=xhttp&security=unknown",
        "xhttp",
        "unknown",
        None,
        None,
        None,
        None,
        None,
        None,
    );
    assert!(!desc.supported);
}

#[test]
fn subscription_capabilities_serde_roundtrip() {
    let caps = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-ws-1",
            "vless://uuid@ws.example.com:443?type=ws&security=tls#Node",
            "ws",
            "tls",
            None,
            None,
            Some("/p"),
            None,
            None,
            None,
        )],
        Vec::new(),
    );

    let json = serde_json::to_string(&caps).unwrap();
    let restored: SubscriptionCapabilities = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, caps);
}

fn sample_capabilities() -> SubscriptionCapabilities {
    aggregate_subscription_capabilities(
        vec![
            build_profile_descriptor_from_vless_params(
                "proxy-ws-1",
                "vless://uuid@ws.example.com:443?type=ws&security=tls#WS",
                "ws",
                "tls",
                None,
                None,
                Some("/ws"),
                None,
                None,
                None,
            ),
            build_profile_descriptor_from_vless_params(
                "proxy-reality-1",
                REALITY_LINK,
                "tcp",
                "reality",
                Some("xtls-rprx-vision"),
                None,
                None,
                Some("sni.example.com"),
                None,
                Some("chrome"),
            ),
        ],
        Vec::new(),
    )
}

#[test]
fn supported_profile_tags_lists_only_supported() {
    let caps = sample_capabilities();
    assert_eq!(
        supported_profile_tags(&caps),
        vec!["proxy-ws-1".to_string(), "proxy-reality-1".to_string()]
    );
}

#[test]
fn preferred_supported_profile_tag_prefers_reality() {
    let caps = sample_capabilities();
    assert_eq!(
        preferred_supported_profile_tag(&caps).as_deref(),
        Some("proxy-reality-1")
    );
}

#[test]
fn preferred_supported_profile_tag_falls_back_to_first_supported() {
    let caps = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-ws-1",
            "vless://uuid@ws.example.com:443?type=ws&security=tls",
            "ws",
            "tls",
            None,
            None,
            None,
            None,
            None,
            None,
        )],
        Vec::new(),
    );
    assert_eq!(
        preferred_supported_profile_tag(&caps).as_deref(),
        Some("proxy-ws-1")
    );
}

#[test]
fn validate_profile_selection_rejects_missing_and_unsupported() {
    let caps = sample_capabilities();

    let missing = validate_profile_selection(&caps, "proxy-missing-1").unwrap_err();
    assert_eq!(missing.code, "profile.not_found");

    let caps_with_unsupported = aggregate_subscription_capabilities(
        vec![
            build_profile_descriptor_from_vless_params(
                "proxy-grpc-1",
                "vless://uuid@host:443?type=grpc&security=tls",
                "grpc",
                "tls",
                None,
                None,
                None,
                None,
                None,
                None,
            ),
            build_profile_descriptor_from_vless_params(
                "proxy-ws-1",
                "vless://uuid@ws.example.com:443?type=ws&security=tls",
                "ws",
                "tls",
                None,
                None,
                None,
                None,
                None,
                None,
            ),
        ],
        Vec::new(),
    );
    let unsupported =
        validate_profile_selection(&caps_with_unsupported, "proxy-grpc-1").unwrap_err();
    assert_eq!(unsupported.code, "profile.unsupported");

    assert!(validate_profile_selection(&caps, "proxy-ws-1").is_ok());
}

#[test]
fn resolve_selected_profile_tag_uses_valid_request() {
    let caps = sample_capabilities();
    let resolved = resolve_selected_profile_tag(&caps, Some("proxy-ws-1"));

    assert_eq!(resolved.tag, "proxy-ws-1");
    assert!(!resolved.fallback_applied);
    assert!(resolved.notice.is_none());
}

#[test]
fn resolve_selected_profile_tag_falls_back_with_notice() {
    let caps = sample_capabilities();
    let resolved = resolve_selected_profile_tag(&caps, Some("proxy-stale-1"));

    assert_eq!(resolved.tag, "proxy-reality-1");
    assert!(resolved.fallback_applied);
    assert_eq!(
        resolved.notice.as_deref(),
        Some("Selected profile is no longer available; switched to proxy-reality-1")
    );
}

#[test]
fn resolve_selected_profile_tag_missing_uses_preferred_without_notice() {
    let caps = sample_capabilities();
    let resolved = resolve_selected_profile_tag(&caps, None);

    assert_eq!(resolved.tag, "proxy-reality-1");
    assert!(resolved.fallback_applied);
    assert!(resolved.notice.is_none());
}
